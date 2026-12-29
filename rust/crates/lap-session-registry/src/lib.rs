//! Owner-scoped manual Android Emulator instance registry; no game, Telegram,
//! provisioning, process launch, network, credentials or identity bypass here.
//! Trusted injected backends must separately own their process, writable AVD,
//! private local authentication and discovered gRPC endpoint.
#![forbid(unsafe_code)]

mod telegram_route;
pub use telegram_route::TelegramRoutes;

use lap_core::{Control, ControlError, ControlKey, Frame};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OwnerId(NonZeroU64);
impl OwnerId {
    /// ID supplied by an already-authenticated local caller. This is not an
    /// authentication mechanism, and a remote message cannot self-assert it.
    pub fn new(id: u64) -> Result<Self, RegistryError> {
        NonZeroU64::new(id).map(Self).ok_or(RegistryError::InvalidOwner)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InstanceId(String);
impl InstanceId {
    pub fn parse(id: &str) -> Result<Self, RegistryError> {
        if id.is_empty() || id.len() > 32 || !id.as_bytes()[0].is_ascii_alphanumeric()
            || !id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
        {
            return Err(RegistryError::InvalidInstanceId);
        }
        Ok(Self(id.to_owned()))
    }
    pub fn as_str(&self) -> &str { &self.0 }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ResourceBudget {
    pub ram_mib: u32,
    pub cpu_millicores: u32,
}
impl ResourceBudget {
    fn valid(self) -> bool { self.ram_mib > 0 && self.cpu_millicores > 0 }
    fn checked_add(self, rhs: Self) -> Option<Self> {
        Some(Self { ram_mib: self.ram_mib.checked_add(rhs.ram_mib)?, cpu_millicores: self.cpu_millicores.checked_add(rhs.cpu_millicores)? })
    }
    fn fits(self, budget: Self) -> bool { self.ram_mib <= budget.ram_mib && self.cpu_millicores <= budget.cpu_millicores }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RegistryLimits {
    pub max_slots: usize,
    pub budget: ResourceBudget,
}

/// Inputs from an owner-approved local configuration, NOT from arbitrary bot
/// messages. avd_root is the existing writable per-AVD data directory, not the
/// shared SDK directory or a generic parent of multiple writable profiles.
pub struct InstanceConfig {
    pub owner: OwnerId,
    pub id: String,
    pub avd_name: String,
    pub avd_root: PathBuf,
    /// None means discover dynamically using that process's private mechanism.
    /// Some(port) is an expected discovered port, never a request to expose it.
    pub expected_grpc_port: Option<u16>,
    pub resources: ResourceBudget,
}

struct RootIdentity {
    canonical: PathBuf,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
}
impl RootIdentity {
    fn resolve(path: &Path) -> Result<Self, RegistryError> {
        let canonical = fs::canonicalize(path).map_err(|_| RegistryError::InvalidAvdRoot)?;
        let metadata = fs::metadata(&canonical).map_err(|_| RegistryError::InvalidAvdRoot)?;
        if !metadata.is_dir() || canonical.parent().is_none() { return Err(RegistryError::InvalidAvdRoot); }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Ok(Self { canonical, device: metadata.dev(), inode: metadata.ino() })
        }
        #[cfg(not(unix))]
        { Ok(Self { canonical }) }
    }
    fn same_directory(&self, other: &Self) -> bool {
        if path_key(&self.canonical) == path_key(&other.canonical) { return true; }
        #[cfg(unix)]
        { self.device == other.device && self.inode == other.inode }
        #[cfg(not(unix))]
        { false }
    }
    fn overlaps(&self, other: &Self) -> bool {
        let left = path_key(&self.canonical);
        let right = path_key(&other.canonical);
        self.same_directory(other) || left.starts_with(&right) || right.starts_with(&left)
    }
    fn still_same(&self) -> bool {
        RootIdentity::resolve(&self.canonical).is_ok_and(|new| self.same_directory(&new) && path_key(&self.canonical) == path_key(&new.canonical)
            && self.same_filesystem_identity(&new))
    }
    fn same_filesystem_identity(&self, other: &Self) -> bool {
        #[cfg(unix)]
        { self.device == other.device && self.inode == other.inode }
        #[cfg(not(unix))]
        { let _ = other; true }
    }
}
fn path_key(path: &Path) -> PathBuf {
    #[cfg(windows)]
    { PathBuf::from(path.to_string_lossy().to_lowercase()) }
    #[cfg(not(windows))]
    { path.to_path_buf() }
}
fn safe_avd(name: &str) -> bool {
    !name.is_empty() && name.len() <= 128 && name.as_bytes()[0].is_ascii_alphanumeric()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

/// Immutable validated config delivered to one injected backend. It must use
/// this exact canonical root/name, not just locate an AVD by a global name.
pub struct ValidatedInstance {
    owner: OwnerId,
    id: InstanceId,
    avd_name: String,
    root: RootIdentity,
    expected_grpc_port: Option<u16>,
    resources: ResourceBudget,
}
impl ValidatedInstance {
    pub fn owner(&self) -> OwnerId { self.owner }
    pub fn id(&self) -> &InstanceId { &self.id }
    pub fn avd_name(&self) -> &str { &self.avd_name }
    pub fn avd_root(&self) -> &Path { &self.root.canonical }
    pub fn expected_grpc_port(&self) -> Option<u16> { self.expected_grpc_port }
    pub fn resources(&self) -> ResourceBudget { self.resources }
}

/// Attestation from a TRUSTED instance-specific backend after launch. These
/// identifiers are opaque, non-secret and unique for a live process/session;
/// never put a bearer token, JWT, raw credential or account data here. This
/// metadata is verified and retained internally, not returned to owners.
#[derive(Clone, PartialEq, Eq)]
pub struct LiveBinding {
    pub instance_id: InstanceId,
    pub avd_name: String,
    pub canonical_avd_root: PathBuf,
    pub owned_process_instance: NonZeroU64,
    pub local_grpc_port: u16,
    pub opaque_auth_scope: NonZeroU64,
    pub process_owned: bool,
    pub loopback_only: bool,
    pub authenticated: bool,
}

/// An independent Control implementation for one configured writable AVD.
/// No PID matching, external process adoption or global shutdown. The process
/// check must consult only its retained owned handle, not a gRPC status or PID
/// scan. live_binding must attest the actual running process/root/endpoint and
/// independently verified local authentication; the registry cannot infer it.
pub trait InstanceBackend: Control {
    fn is_owned_process_running(&self) -> Result<bool, ControlError>;
    fn live_binding(&self) -> Result<LiveBinding, ControlError>;
}

/// Backend creation is side-effect-free with respect to the device/process:
/// no launch, login, installation, network, credentials or data copying.
pub trait BackendFactory {
    fn create(&self, instance: &ValidatedInstance) -> Result<Arc<dyn InstanceBackend>, ControlError>;
}
impl<F> BackendFactory for F where F: Fn(&ValidatedInstance) -> Result<Arc<dyn InstanceBackend>, ControlError> {
    fn create(&self, instance: &ValidatedInstance) -> Result<Arc<dyn InstanceBackend>, ControlError> { self(instance) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegistryError {
    InvalidOwner, InvalidInstanceId, InvalidAvdName, InvalidAvdRoot, InvalidLimits, InvalidResourceBudget,
    DuplicateInstance, DuplicateWritableAvd, DuplicatePort, DuplicateBackend,
    NotOwnedOrMissing, SelectionRequired, BudgetExceeded, NotRunning, Quarantined, AmbiguousBackend,
    BackendFailed, StopUnconfirmed, StateUnavailable,
}
impl fmt::Display for RegistryError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::InvalidOwner => "Invalid authenticated owner.",
            Self::InvalidInstanceId => "Invalid instance identifier.",
            Self::InvalidAvdName => "Invalid AVD name.",
            Self::InvalidAvdRoot => "Invalid or changed writable AVD directory.",
            Self::InvalidLimits => "Configure two to five independent instance slots.",
            Self::InvalidResourceBudget => "A positive resource allocation must fit the configured budget.",
            Self::DuplicateInstance => "Instance identifiers must be unique.",
            Self::DuplicateWritableAvd => "Writable AVD names/directories must be distinct and nonoverlapping.",
            Self::DuplicatePort => "Expected local ports must be unique and nonzero.",
            Self::DuplicateBackend => "Each instance requires a distinct owned backend.",
            Self::NotOwnedOrMissing => "Instance is unavailable to this owner.",
            Self::SelectionRequired => "Select an explicit owned instance first.",
            Self::BudgetExceeded => "Configured RAM/CPU or active-slot budget would be exceeded.",
            Self::NotRunning => "Selected owned instance is not running.",
            Self::Quarantined => "Instance lifecycle is unconfirmed; only safe recovery is permitted.",
            Self::AmbiguousBackend => "Backend isolation or ownership could not be verified; operations blocked.",
            Self::BackendFailed => "Owned backend operation failed.",
            Self::StopUnconfirmed => "Owned process exit could not be confirmed; resources remain reserved.",
            Self::StateUnavailable => "Instance registry state is unavailable.",
        })
    }
}
impl std::error::Error for RegistryError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readiness { Ready, Booting, Unknown }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstanceStatus { Stopped, Running(Readiness), Quarantined }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstanceSummary {
    pub id: InstanceId,
    pub avd_name: String,
    pub resources: ResourceBudget,
}

enum Lifecycle { Stopped, Running(LiveBinding), Faulted { ambiguous: bool } }
struct Entry { spec: ValidatedInstance, backend: Arc<dyn InstanceBackend>, gate: Mutex<Lifecycle> }
struct Reservation { resources: ResourceBudget, binding: Option<LiveBinding>, ambiguous: bool }
#[derive(Default)]
struct State { selected: BTreeMap<OwnerId, InstanceId>, reservations: BTreeMap<InstanceId, Reservation> }

pub struct SessionRegistry {
    limits: RegistryLimits,
    entries: BTreeMap<InstanceId, Arc<Entry>>,
    state: Mutex<State>,
    // Lifecycle changes serialize globally so a new backend cannot introduce an
    // ambiguous binding while a manual command starts on an existing instance.
    // Normal operations on different instances can run in parallel; per-entry
    // gate serializes operations within one instance. Never acquire the write
    // lock while holding an entry gate, or call a backend under state mutex.
    admission: RwLock<()>,
    // One scoped Telegram grant set per registry; no overlapping replacement.
    telegram_active: std::sync::atomic::AtomicBool,
}
impl SessionRegistry {
    pub fn new(limits: RegistryLimits, configs: Vec<InstanceConfig>, factory: &impl BackendFactory) -> Result<Self, RegistryError> {
        if !(2..=5).contains(&limits.max_slots) || !(2..=limits.max_slots).contains(&configs.len()) { return Err(RegistryError::InvalidLimits); }
        if !limits.budget.valid() { return Err(RegistryError::InvalidResourceBudget); }
        let mut specs: Vec<ValidatedInstance> = Vec::new();
        let mut ids = BTreeSet::new();
        let mut names = BTreeSet::new();
        let mut ports = BTreeSet::new();
        // Validate ALL configurations before constructing any backend.
        for config in configs {
            let id = InstanceId::parse(&config.id)?;
            if !ids.insert(id.clone()) { return Err(RegistryError::DuplicateInstance); }
            if !safe_avd(&config.avd_name) { return Err(RegistryError::InvalidAvdName); }
            if !names.insert(config.avd_name.to_ascii_lowercase()) { return Err(RegistryError::DuplicateWritableAvd); }
            if !config.resources.valid() || !config.resources.fits(limits.budget) { return Err(RegistryError::InvalidResourceBudget); }
            if let Some(port) = config.expected_grpc_port {
                if port == 0 || !ports.insert(port) { return Err(RegistryError::DuplicatePort); }
            }
            let root = RootIdentity::resolve(&config.avd_root)?;
            if specs.iter().any(|other| other.root.overlaps(&root)) { return Err(RegistryError::DuplicateWritableAvd); }
            specs.push(ValidatedInstance { owner: config.owner, id, avd_name: config.avd_name, root,
                expected_grpc_port: config.expected_grpc_port, resources: config.resources });
        }
        let mut entries: BTreeMap<InstanceId, Arc<Entry>> = BTreeMap::new();
        for spec in specs {
            let backend = factory.create(&spec).map_err(|_| RegistryError::BackendFailed)?;
            if entries.values().any(|entry| Arc::ptr_eq(&entry.backend, &backend)) { return Err(RegistryError::DuplicateBackend); }
            // Construction must not adopt a running instance. Fail before any
            // routing, without stopping a potentially unrelated process.
            if backend.is_owned_process_running().map_err(|_| RegistryError::BackendFailed)? { return Err(RegistryError::AmbiguousBackend); }
            entries.insert(spec.id.clone(), Arc::new(Entry { spec, backend, gate: Mutex::new(Lifecycle::Stopped) }));
        }
        Ok(Self { limits, entries, state: Mutex::new(State::default()), admission: RwLock::new(()), telegram_active: false.into() })
    }
    fn state(&self) -> Result<MutexGuard<'_, State>, RegistryError> { self.state.lock().map_err(|_| RegistryError::StateUnavailable) }
    fn owned_entry(&self, owner: OwnerId, id: &InstanceId) -> Result<Arc<Entry>, RegistryError> {
        self.entries.get(id).filter(|entry| entry.spec.owner == owner).cloned().ok_or(RegistryError::NotOwnedOrMissing)
    }
    /// No implicit fallback, even when there is just one owned instance. The
    /// selected target is resolved once, before a manual operation, so a later
    /// selection change cannot redirect an in-flight command.
    fn resolve(&self, owner: OwnerId, target: Option<&str>) -> Result<Arc<Entry>, RegistryError> {
        let id = match target {
            Some(id) => InstanceId::parse(id)?,
            None => self.state()?.selected.get(&owner).cloned().ok_or(RegistryError::SelectionRequired)?,
        };
        self.owned_entry(owner, &id)
    }
    pub fn select(&self, owner: OwnerId, id: &str) -> Result<(), RegistryError> {
        let id = InstanceId::parse(id)?;
        self.owned_entry(owner, &id)?;
        self.state()?.selected.insert(owner, id);
        Ok(())
    }
    pub fn selected(&self, owner: OwnerId) -> Result<Option<InstanceId>, RegistryError> { Ok(self.state()?.selected.get(&owner).cloned()) }
    pub fn list_owned(&self, owner: OwnerId) -> Vec<InstanceSummary> {
        self.entries.values().filter(|entry| entry.spec.owner == owner).map(|entry| InstanceSummary {
            id: entry.spec.id.clone(), avd_name: entry.spec.avd_name.clone(), resources: entry.spec.resources,
        }).collect()
    }
    pub fn reserved_for_owner(&self, owner: OwnerId) -> Result<ResourceBudget, RegistryError> {
        let state = self.state()?;
        state.reservations.iter().filter(|(id, _)| self.entries.get(*id).is_some_and(|entry| entry.spec.owner == owner))
            .try_fold(ResourceBudget::default(), |sum, (_, res)| sum.checked_add(res.resources).ok_or(RegistryError::StateUnavailable))
    }
    fn lock_entry(entry: &Entry) -> Result<MutexGuard<'_, Lifecycle>, RegistryError> { entry.gate.lock().map_err(|_| RegistryError::StateUnavailable) }
    fn reserve(&self, entry: &Entry) -> Result<(), RegistryError> {
        let mut state = self.state()?;
        if state.reservations.values().any(|reservation| reservation.ambiguous) { return Err(RegistryError::AmbiguousBackend); }
        if state.reservations.contains_key(&entry.spec.id) { return Err(RegistryError::StateUnavailable); }
        let used = state.reservations.values().try_fold(ResourceBudget::default(), |sum, reservation| sum.checked_add(reservation.resources).ok_or(RegistryError::BudgetExceeded))?;
        if state.reservations.len() >= self.limits.max_slots || !used.checked_add(entry.spec.resources).is_some_and(|total| total.fits(self.limits.budget)) { return Err(RegistryError::BudgetExceeded); }
        state.reservations.insert(entry.spec.id.clone(), Reservation { resources: entry.spec.resources, binding: None, ambiguous: false });
        Ok(())
    }
    fn release(&self, entry: &Entry, lifecycle: &mut Lifecycle) -> Result<(), RegistryError> {
        self.state()?.reservations.remove(&entry.spec.id);
        *lifecycle = Lifecycle::Stopped;
        Ok(())
    }
    fn any_ambiguity(&self) -> Result<bool, RegistryError> { Ok(self.state()?.reservations.values().any(|reservation| reservation.ambiguous)) }
    fn quarantine(&self, entry: &Entry, lifecycle: &mut Lifecycle, ambiguous: bool) -> Result<(), RegistryError> {
        let mut state = self.state()?;
        let reservation = state.reservations.get_mut(&entry.spec.id).ok_or(RegistryError::StateUnavailable)?;
        reservation.ambiguous |= ambiguous;
        *lifecycle = Lifecycle::Faulted { ambiguous: reservation.ambiguous };
        Ok(())
    }
    fn validate_binding(entry: &Entry, binding: &LiveBinding) -> bool {
        binding.instance_id == entry.spec.id && binding.avd_name == entry.spec.avd_name
            && path_key(&binding.canonical_avd_root) == path_key(entry.spec.avd_root())
            && entry.spec.root.still_same() && binding.local_grpc_port != 0
            && entry.spec.expected_grpc_port.is_none_or(|port| port == binding.local_grpc_port)
            && binding.process_owned && binding.loopback_only && binding.authenticated
    }
    fn claim_binding(&self, entry: &Entry, binding: &LiveBinding) -> Result<(), RegistryError> {
        let mut state = self.state()?;
        // Dynamic discovery cannot take another configured expected port, even
        // for a stopped slot. No actual OS socket reservation is claimed here.
        if self.entries.values().any(|other| other.spec.id != entry.spec.id && other.spec.expected_grpc_port == Some(binding.local_grpc_port)) {
            return Err(RegistryError::AmbiguousBackend);
        }
        if state.reservations.iter().any(|(id, reservation)| id != &entry.spec.id && (reservation.ambiguous || reservation.binding.as_ref().is_some_and(|other|
            other.local_grpc_port == binding.local_grpc_port || other.owned_process_instance == binding.owned_process_instance || other.opaque_auth_scope == binding.opaque_auth_scope))) {
            return Err(RegistryError::AmbiguousBackend);
        }
        state.reservations.get_mut(&entry.spec.id).ok_or(RegistryError::StateUnavailable)?.binding = Some(binding.clone());
        Ok(())
    }
    fn reconcile_exit(&self, entry: &Entry, lifecycle: &mut Lifecycle) -> Result<(), RegistryError> {
        if matches!(lifecycle, Lifecycle::Stopped) {
            match entry.backend.is_owned_process_running() {
                Ok(false) => return Ok(()),
                // A process appearing outside registry start must not be adopted,
                // restarted, or killed. Account for the unknown slot even if
                // that exceeds the budget, and block admissions until verified
                // exit. An unavailable process check is also fail-closed.
                _ => {
                    let mut state = self.state()?;
                    state.reservations.insert(entry.spec.id.clone(), Reservation {
                        resources: entry.spec.resources, binding: None, ambiguous: true,
                    });
                    *lifecycle = Lifecycle::Faulted { ambiguous: true };
                    return Err(RegistryError::AmbiguousBackend);
                }
            }
        }
        match entry.backend.is_owned_process_running() {
            Ok(false) => self.release(entry, lifecycle),
            Ok(true) => Ok(()),
            Err(_) => {
                let ambiguous = matches!(lifecycle, Lifecycle::Faulted { ambiguous: true });
                self.quarantine(entry, lifecycle, ambiguous)?;
                Err(RegistryError::StopUnconfirmed)
            }
        }
    }
    /// Check actual process/root/auth binding each operation, not merely a
    /// remembered port/AVD name. Changed/missing attestation fails closed.
    fn verify_running(&self, entry: &Entry, lifecycle: &mut Lifecycle) -> Result<(), RegistryError> {
        self.reconcile_exit(entry, lifecycle)?;
        let expected = match lifecycle {
            Lifecycle::Stopped => return Err(RegistryError::NotRunning),
            Lifecycle::Faulted { ambiguous: true } => return Err(RegistryError::AmbiguousBackend),
            Lifecycle::Faulted { ambiguous: false } => return Err(RegistryError::Quarantined),
            Lifecycle::Running(binding) => binding.clone(),
        };
        if self.any_ambiguity()? { return Err(RegistryError::AmbiguousBackend); }
        let current = entry.backend.live_binding();
        if !current.is_ok_and(|binding| Self::validate_binding(entry, &binding) && binding == expected) {
            self.quarantine(entry, lifecycle, true)?;
            return Err(RegistryError::AmbiguousBackend);
        }
        Ok(())
    }
    fn stop_and_verify(&self, entry: &Entry, lifecycle: &mut Lifecycle) -> Result<(), RegistryError> {
        // Only used for a trusted retained owned handle with no known identity
        // conflict. Never use on an ambiguous/possibly shared binding.
        let graceful = entry.backend.stop().is_ok();
        match entry.backend.is_owned_process_running() {
            Ok(false) => {
                self.release(entry, lifecycle)?;
                if graceful { Ok(()) } else { Err(RegistryError::BackendFailed) }
            }
            _ => {
                self.quarantine(entry, lifecycle, false)?;
                Err(RegistryError::StopUnconfirmed)
            }
        }
    }
    pub fn start(&self, owner: OwnerId, target: Option<&str>) -> Result<(), RegistryError> {
        let _admission = self.admission.write().map_err(|_| RegistryError::StateUnavailable)?;
        let entry = self.resolve(owner, target)?;
        let mut lifecycle = Self::lock_entry(&entry)?;
        self.reconcile_exit(&entry, &mut lifecycle)?;
        match &*lifecycle {
            Lifecycle::Running(_) => return self.verify_running(&entry, &mut lifecycle),
            Lifecycle::Faulted { ambiguous: true } => return Err(RegistryError::AmbiguousBackend),
            Lifecycle::Faulted { ambiguous: false } => return Err(RegistryError::Quarantined),
            Lifecycle::Stopped => {},
        }
        if !entry.spec.root.still_same() { return Err(RegistryError::InvalidAvdRoot); }
        self.reserve(&entry)?;
        // Reserve before invoking the backend; on uncertain failure retain
        // resources and block further access, not assume a process was stopped.
        *lifecycle = Lifecycle::Faulted { ambiguous: false };
        if entry.backend.start().is_err() {
            let _ = self.stop_and_verify(&entry, &mut lifecycle);
            return Err(RegistryError::BackendFailed);
        }
        if entry.backend.is_owned_process_running() != Ok(true) {
            let _ = self.stop_and_verify(&entry, &mut lifecycle);
            return Err(RegistryError::BackendFailed);
        }
        let binding = match entry.backend.live_binding() {
            Ok(binding) => binding,
            Err(_) => {
                // No authenticated binding can be established. Trusted stop
                // uses the retained process only; never attempt gRPC control.
                let _ = self.stop_and_verify(&entry, &mut lifecycle);
                return Err(RegistryError::BackendFailed);
            }
        };
        if !Self::validate_binding(&entry, &binding) || self.claim_binding(&entry, &binding).is_err() {
            // A duplicate process/auth/port or wrong root may identify another
            // instance. Do NOT call stop using a conflicting ownership claim.
            // Quarantine until the trusted process-only handle confirms exit.
            self.quarantine(&entry, &mut lifecycle, true)?;
            return Err(RegistryError::AmbiguousBackend);
        }
        *lifecycle = Lifecycle::Running(binding);
        Ok(())
    }
    pub fn stop(&self, owner: OwnerId, target: Option<&str>) -> Result<(), RegistryError> {
        let _admission = self.admission.write().map_err(|_| RegistryError::StateUnavailable)?;
        let entry = self.resolve(owner, target)?;
        let mut lifecycle = Self::lock_entry(&entry)?;
        // If a nonambiguous process check fails, a trusted stop may still
        // use its owned handle. Quarantine retains the budget until verified.
        let _ = self.reconcile_exit(&entry, &mut lifecycle);
        if matches!(*lifecycle, Lifecycle::Stopped) { return Ok(()); }
        if matches!(*lifecycle, Lifecycle::Faulted { ambiguous: true }) || self.any_ambiguity()? { return Err(RegistryError::AmbiguousBackend); }
        if matches!(*lifecycle, Lifecycle::Running(_)) {
            match self.verify_running(&entry, &mut lifecycle) {
                Ok(()) => {},
                Err(RegistryError::NotRunning) if matches!(*lifecycle, Lifecycle::Stopped) => return Ok(()),
                Err(error) => return Err(error),
            }
        }
        self.stop_and_verify(&entry, &mut lifecycle)
    }
    pub fn status(&self, owner: OwnerId, target: Option<&str>) -> Result<InstanceStatus, RegistryError> {
        let _admission = self.admission.read().map_err(|_| RegistryError::StateUnavailable)?;
        let entry = self.resolve(owner, target)?;
        let mut lifecycle = Self::lock_entry(&entry)?;
        let _ = self.reconcile_exit(&entry, &mut lifecycle);
        match *lifecycle {
            Lifecycle::Stopped => Ok(InstanceStatus::Stopped),
            Lifecycle::Faulted { .. } => Ok(InstanceStatus::Quarantined),
            Lifecycle::Running(_) => {
                match self.verify_running(&entry, &mut lifecycle) {
                    Ok(()) => {},
                    Err(RegistryError::NotRunning) if matches!(*lifecycle, Lifecycle::Stopped) => return Ok(InstanceStatus::Stopped),
                    Err(error) => return Err(error),
                }
                let raw = entry.backend.status().map_err(|_| RegistryError::BackendFailed)?;
                // Never reflect arbitrary backend text (it may contain secrets).
                let readiness = match raw.as_str() { "ready" => Readiness::Ready, "booting" => Readiness::Booting, _ => Readiness::Unknown };
                Ok(InstanceStatus::Running(readiness))
            }
        }
    }
    fn with_running<T>(&self, owner: OwnerId, target: Option<&str>, call: impl FnOnce(&dyn InstanceBackend) -> Result<T, ControlError>) -> Result<T, RegistryError> {
        let _admission = self.admission.read().map_err(|_| RegistryError::StateUnavailable)?;
        let entry = self.resolve(owner, target)?;
        let mut lifecycle = Self::lock_entry(&entry)?;
        self.verify_running(&entry, &mut lifecycle)?;
        call(entry.backend.as_ref()).map_err(|_| RegistryError::BackendFailed)
    }
    pub fn screenshot(&self, owner: OwnerId, target: Option<&str>) -> Result<Frame, RegistryError> { self.with_running(owner, target, |backend| backend.screenshot()) }
    pub fn tap(&self, owner: OwnerId, target: Option<&str>, x: u32, y: u32) -> Result<(), RegistryError> { self.with_running(owner, target, |backend| backend.tap(x,y)) }
    pub fn swipe(&self, owner: OwnerId, target: Option<&str>, x1: u32, y1: u32, x2: u32, y2: u32, duration_ms: u32) -> Result<(), RegistryError> {
        self.with_running(owner, target, |backend| backend.swipe(x1,y1,x2,y2,duration_ms))
    }
    pub fn key(&self, owner: OwnerId, target: Option<&str>, key: ControlKey) -> Result<(), RegistryError> { self.with_running(owner, target, |backend| backend.key(key)) }
}

#[cfg(test)]
mod tests {
    mod telegram;
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::sync::Barrier;
    use std::thread;

    static TEMP_ID: AtomicU64 = AtomicU64::new(1);
    struct Roots(PathBuf);
    impl Roots {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("lap-session-test-{}-{}", std::process::id(), TEMP_ID.fetch_add(1, Ordering::Relaxed)));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn create(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir(&path).unwrap();
            path
        }
    }
    impl Drop for Roots { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }
    fn owner(n: u64) -> OwnerId { OwnerId::new(n).unwrap() }
    const SLOT: ResourceBudget = ResourceBudget { ram_mib: 3072, cpu_millicores: 1000 };
    fn limits(slots: usize, active: u32) -> RegistryLimits {
        RegistryLimits { max_slots: slots, budget: ResourceBudget { ram_mib: SLOT.ram_mib * active, cpu_millicores: SLOT.cpu_millicores * active } }
    }
    fn config(owner: OwnerId, id: &str, root: PathBuf, port: Option<u16>) -> InstanceConfig {
        InstanceConfig { owner, id: id.into(), avd_name: format!("avd_{id}"), avd_root: root, expected_grpc_port: port, resources: SLOT }
    }
    fn no_factory(_: &ValidatedInstance) -> Result<Arc<dyn InstanceBackend>, ControlError> { panic!("invalid config must be rejected before creating a backend") }

    struct Fake {
        marker: u32,
        running: AtomicBool,
        fail_start: AtomicBool,
        fail_stop: AtomicBool,
        fail_process_check: AtomicBool,
        starts: AtomicUsize,
        stops: AtomicUsize,
        touches: AtomicUsize,
        binding: Mutex<LiveBinding>,
        screen_barriers: Mutex<Option<(Arc<Barrier>, Arc<Barrier>)>>,
    }
    impl Fake {
        fn new(spec: &ValidatedInstance, marker: u32) -> Self {
            Self {
                marker, running: false.into(), fail_start: false.into(), fail_stop: false.into(), fail_process_check: false.into(),
                starts: 0.into(), stops: 0.into(), touches: 0.into(), screen_barriers: Mutex::new(None),
                binding: Mutex::new(LiveBinding { instance_id: spec.id().clone(), avd_name: spec.avd_name().into(),
                    canonical_avd_root: spec.avd_root().into(), owned_process_instance: NonZeroU64::new(u64::from(marker)).unwrap(),
                    local_grpc_port: spec.expected_grpc_port().unwrap_or(8500 + marker as u16),
                    opaque_auth_scope: NonZeroU64::new(100 + u64::from(marker)).unwrap(), process_owned: true, loopback_only: true, authenticated: true }),
            }
        }
        fn failed() -> ControlError { ControlError::new("private backend diagnostic must not escape") }
    }
    impl Control for Fake {
        fn start(&self) -> Result<(), ControlError> {
            self.starts.fetch_add(1, Ordering::SeqCst);
            self.running.store(true, Ordering::SeqCst); // partial start may fail after spawning
            if self.fail_start.load(Ordering::SeqCst) { Err(Self::failed()) } else { Ok(()) }
        }
        fn stop(&self) -> Result<(), ControlError> {
            self.stops.fetch_add(1, Ordering::SeqCst);
            if self.fail_stop.load(Ordering::SeqCst) { return Err(Self::failed()); }
            self.running.store(false, Ordering::SeqCst);
            Ok(())
        }
        fn status(&self) -> Result<String, ControlError> { Ok("ready".into()) }
        fn screenshot(&self) -> Result<Frame, ControlError> {
            if let Some((entered, release)) = self.screen_barriers.lock().unwrap().take() { entered.wait(); release.wait(); }
            // Synthetic marker, no real screen bytes.
            Ok(Frame { png: vec![self.marker as u8], width: self.marker, height: 1 })
        }
        fn tap(&self, _x: u32, _y: u32) -> Result<(), ControlError> { self.touches.fetch_add(1, Ordering::SeqCst); Ok(()) }
        fn swipe(&self, _x1: u32, _y1: u32, _x2: u32, _y2: u32, _duration_ms: u32) -> Result<(), ControlError> { self.touches.fetch_add(1, Ordering::SeqCst); Ok(()) }
        fn key(&self, _key: ControlKey) -> Result<(), ControlError> { self.touches.fetch_add(1, Ordering::SeqCst); Ok(()) }
    }
    impl InstanceBackend for Fake {
        fn is_owned_process_running(&self) -> Result<bool, ControlError> {
            if self.fail_process_check.load(Ordering::SeqCst) { Err(Self::failed()) } else { Ok(self.running.load(Ordering::SeqCst)) }
        }
        fn live_binding(&self) -> Result<LiveBinding, ControlError> {
            if self.running.load(Ordering::SeqCst) { Ok(self.binding.lock().unwrap().clone()) } else { Err(Self::failed()) }
        }
    }
    fn fixture(configs: Vec<InstanceConfig>, limits: RegistryLimits) -> (Arc<SessionRegistry>, BTreeMap<String, Arc<Fake>>) {
        let map = Mutex::new(BTreeMap::new());
        let factory = |spec: &ValidatedInstance| -> Result<Arc<dyn InstanceBackend>, ControlError> {
            let mut map = map.lock().unwrap();
            let marker = u32::try_from(map.len() + 1).unwrap();
            let backend = Arc::new(Fake::new(spec, marker));
            map.insert(spec.id().as_str().to_owned(), Arc::clone(&backend));
            Ok(backend)
        };
        let registry = SessionRegistry::new(limits, configs, &factory).unwrap();
        (Arc::new(registry), map.into_inner().unwrap())
    }
    #[test]
    fn rejects_invalid_and_duplicate_configurations_before_factory() {
        let roots = Roots::new();
        let a = roots.create("a"); let b = roots.create("b");
        let one = owner(1);
        assert_eq!(SessionRegistry::new(limits(2, 2), vec![config(one,"a",a.clone(),None),config(one,"a",b.clone(),None)], &no_factory).err(), Some(RegistryError::DuplicateInstance));
        assert_eq!(SessionRegistry::new(limits(2, 2), vec![config(one,"a",a.clone(),None),config(one,"b",a.clone(),None)], &no_factory).err(), Some(RegistryError::DuplicateWritableAvd));
        let nested = a.join("nested"); fs::create_dir(&nested).unwrap();
        assert_eq!(SessionRegistry::new(limits(2, 2), vec![config(one,"a",a.clone(),None),config(one,"b",nested,None)], &no_factory).err(), Some(RegistryError::DuplicateWritableAvd));
        let mut duplicate_name = config(one,"b",b.clone(),None); duplicate_name.avd_name = "AVD_A".into();
        assert_eq!(SessionRegistry::new(limits(2, 2), vec![config(one,"a",a.clone(),None),duplicate_name], &no_factory).err(), Some(RegistryError::DuplicateWritableAvd));
        assert_eq!(SessionRegistry::new(limits(2, 2), vec![config(one,"a",a.clone(),Some(8554)),config(one,"b",b.clone(),Some(8554))], &no_factory).err(), Some(RegistryError::DuplicatePort));
        assert_eq!(SessionRegistry::new(limits(2, 2), vec![config(one,"Invalid",a.clone(),None),config(one,"b",b.clone(),None)], &no_factory).err(), Some(RegistryError::InvalidInstanceId));
        assert_eq!(SessionRegistry::new(limits(6, 6), vec![config(one,"a",a.clone(),None),config(one,"b",b.clone(),None)], &no_factory).err(), Some(RegistryError::InvalidLimits));
        assert_eq!(SessionRegistry::new(limits(2, 0), vec![config(one,"a",a.clone(),None),config(one,"b",b.clone(),None)], &no_factory).err(), Some(RegistryError::InvalidResourceBudget));
    }
    #[cfg(unix)]
    #[test]
    fn rejects_symlink_alias_and_replaced_root() {
        use std::os::unix::fs::symlink;
        let roots = Roots::new(); let a = roots.create("a"); let b = roots.create("b"); let alias = roots.0.join("alias");
        symlink(&a, &alias).unwrap();
        assert_eq!(SessionRegistry::new(limits(2,2), vec![config(owner(1),"a",a.clone(),None),config(owner(1),"b",alias,None)], &no_factory).err(), Some(RegistryError::DuplicateWritableAvd));
        let (registry, backends) = fixture(vec![config(owner(1),"a",a.clone(),None),config(owner(1),"b",b,None)], limits(2,2));
        let moved = roots.0.join("old_a"); fs::rename(&a,&moved).unwrap(); fs::create_dir(&a).unwrap();
        assert_eq!(registry.start(owner(1),Some("a")),Err(RegistryError::InvalidAvdRoot));
        assert_eq!(backends["a"].starts.load(Ordering::SeqCst),0);
    }
    #[test]
    fn owner_selection_and_commands_never_cross_route_or_fallback() {
        let roots = Roots::new();
        let (registry, backends) = fixture(vec![config(owner(1),"a1",roots.create("a1"),None),config(owner(1),"a2",roots.create("a2"),None),config(owner(2),"b1",roots.create("b1"),None)], limits(3,3));
        assert_eq!(registry.list_owned(owner(1)).len(),2);
        assert_eq!(registry.list_owned(owner(2)).len(),1);
        assert!(registry.list_owned(owner(3)).is_empty());
        assert_eq!(registry.start(owner(1),None), Err(RegistryError::SelectionRequired));
        assert_eq!(registry.select(owner(1),"b1"),Err(RegistryError::NotOwnedOrMissing));
        assert_eq!(registry.select(owner(1),"missing"),Err(RegistryError::NotOwnedOrMissing));
        registry.select(owner(1),"a1").unwrap(); registry.select(owner(2),"b1").unwrap();
        registry.start(owner(1),None).unwrap(); registry.start(owner(2),None).unwrap();
        assert_eq!(registry.status(owner(1),None).unwrap(),InstanceStatus::Running(Readiness::Ready));
        assert_eq!(registry.screenshot(owner(1),None).unwrap().width,backends["a1"].marker);
        assert_eq!(registry.screenshot(owner(2),None).unwrap().width,backends["b1"].marker);
        assert_eq!(registry.screenshot(owner(1),Some("a2")),Err(RegistryError::NotRunning));
        assert_eq!(registry.tap(owner(2),Some("a1"),1,1),Err(RegistryError::NotOwnedOrMissing));
        registry.tap(owner(1),None,1,1).unwrap(); registry.swipe(owner(2),None,1,1,2,2,100).unwrap(); registry.key(owner(2),None,ControlKey::Back).unwrap();
        assert_eq!(backends["a1"].touches.load(Ordering::SeqCst),1);
        assert_eq!(backends["a2"].touches.load(Ordering::SeqCst),0);
        assert_eq!(backends["b1"].touches.load(Ordering::SeqCst),2);
        registry.select(owner(1),"a2").unwrap();
        assert_eq!(registry.selected(owner(2)).unwrap().unwrap().as_str(),"b1");
        assert_eq!(registry.tap(owner(1),None,1,1),Err(RegistryError::NotRunning));
        registry.stop(owner(1),Some("a1")).unwrap(); registry.stop(owner(2),None).unwrap();
    }
    #[test]
    fn concurrent_selection_change_does_not_redirect_in_flight_screenshot() {
        let roots = Roots::new();
        let (registry, backends) = fixture(vec![config(owner(1),"a",roots.create("a"),None),config(owner(1),"b",roots.create("b"),None)],limits(2,2));
        registry.start(owner(1),Some("a")).unwrap(); registry.start(owner(1),Some("b")).unwrap(); registry.select(owner(1),"a").unwrap();
        let entered=Arc::new(Barrier::new(2)); let release=Arc::new(Barrier::new(2));
        *backends["a"].screen_barriers.lock().unwrap()=Some((Arc::clone(&entered),Arc::clone(&release)));
        let worker=Arc::clone(&registry); let join=thread::spawn(move || worker.screenshot(owner(1),None).unwrap().width);
        entered.wait(); registry.select(owner(1),"b").unwrap(); release.wait();
        assert_eq!(join.join().unwrap(),backends["a"].marker);
        assert_eq!(registry.screenshot(owner(1),None).unwrap().width,backends["b"].marker);
    }
    #[test]
    fn concurrent_start_and_stop_are_idempotent_per_owned_process() {
        let roots=Roots::new(); let (registry, backends)=fixture(vec![config(owner(1),"a",roots.create("a"),None),config(owner(1),"b",roots.create("b"),None)],limits(2,2));
        for start in [true,false] {
            let barrier=Arc::new(Barrier::new(8));
            let workers:Vec<_>=(0..8).map(|_| {let r=Arc::clone(&registry);let b=Arc::clone(&barrier);thread::spawn(move || {b.wait();if start {r.start(owner(1),Some("a"))}else{r.stop(owner(1),Some("a"))}})}).collect();
            for worker in workers { worker.join().unwrap().unwrap(); }
        }
        assert_eq!(backends["a"].starts.load(Ordering::SeqCst),1);
        assert_eq!(backends["a"].stops.load(Ordering::SeqCst),1);
        assert_eq!(registry.reserved_for_owner(owner(1)).unwrap(),ResourceBudget::default());
    }
    #[test]
    fn concurrent_budget_race_allows_only_capacity_and_releases_after_exit() {
        let roots=Roots::new();let (registry, backends)=fixture(vec![config(owner(1),"a",roots.create("a"),None),config(owner(1),"b",roots.create("b"),None)],limits(2,1));
        let barrier=Arc::new(Barrier::new(2));
        let workers:Vec<_>=["a","b"].into_iter().map(|id| {let r=Arc::clone(&registry);let b=Arc::clone(&barrier);thread::spawn(move || {b.wait();(id,r.start(owner(1),Some(id)))})}).collect();
        let results:Vec<_>=workers.into_iter().map(|worker|worker.join().unwrap()).collect();
        assert_eq!(results.iter().filter(|(_,r)|r.is_ok()).count(),1);
        assert_eq!(results.iter().filter(|(_,r)|*r==Err(RegistryError::BudgetExceeded)).count(),1);
        assert_eq!(registry.reserved_for_owner(owner(1)).unwrap(),SLOT);
        let running=results.iter().find(|(_,r)|r.is_ok()).unwrap().0;
        let waiting=results.iter().find(|(_,r)|r.is_err()).unwrap().0;
        assert_eq!(backends[waiting].starts.load(Ordering::SeqCst),0);
        registry.stop(owner(1),Some(running)).unwrap(); registry.start(owner(1),Some(waiting)).unwrap();
    }
    #[test]
    fn unconfirmed_stop_keeps_budget_and_can_retry_owned_handle() {
        let roots=Roots::new();let (registry,backends)=fixture(vec![config(owner(1),"a",roots.create("a"),None),config(owner(1),"b",roots.create("b"),None)],limits(2,1));
        registry.start(owner(1),Some("a")).unwrap(); backends["a"].fail_stop.store(true,Ordering::SeqCst);
        assert_eq!(registry.stop(owner(1),Some("a")),Err(RegistryError::StopUnconfirmed));
        assert_eq!(registry.status(owner(1),Some("a")).unwrap(),InstanceStatus::Quarantined);
        assert_eq!(registry.reserved_for_owner(owner(1)).unwrap(),SLOT);
        assert_eq!(registry.start(owner(1),Some("b")),Err(RegistryError::BudgetExceeded));
        assert_eq!(registry.tap(owner(1),Some("a"),1,1),Err(RegistryError::Quarantined));
        backends["a"].fail_stop.store(false,Ordering::SeqCst); registry.stop(owner(1),Some("a")).unwrap();
        registry.start(owner(1),Some("b")).unwrap();
    }
    #[test]
    fn duplicate_live_process_port_or_auth_quarantines_without_wrong_stop() {
        for conflict in 0..3 {
            let roots=Roots::new();let (registry,backends)=fixture(vec![config(owner(1),"a",roots.create("a"),None),config(owner(2),"b",roots.create("b"),None)],limits(2,2));
            registry.start(owner(1),Some("a")).unwrap();
            let a=backends["a"].binding.lock().unwrap().clone();
            { let mut b=backends["b"].binding.lock().unwrap(); match conflict {0=>b.owned_process_instance=a.owned_process_instance,1=>b.local_grpc_port=a.local_grpc_port,_=>b.opaque_auth_scope=a.opaque_auth_scope} }
            assert_eq!(registry.start(owner(2),Some("b")),Err(RegistryError::AmbiguousBackend));
            assert_eq!(backends["b"].stops.load(Ordering::SeqCst),0);
            assert_eq!(registry.stop(owner(1),Some("a")),Err(RegistryError::AmbiguousBackend));
            assert_eq!(registry.stop(owner(2),Some("b")),Err(RegistryError::AmbiguousBackend));
            assert_eq!(registry.tap(owner(1),Some("a"),1,1),Err(RegistryError::AmbiguousBackend));
            assert_eq!(registry.status(owner(2),Some("b")).unwrap(),InstanceStatus::Quarantined);
            assert_eq!(registry.reserved_for_owner(owner(2)).unwrap(),SLOT);
            // Simulate trusted local operator resolving the ambiguity, not a
            // registry kill. Only independently verified owned exit releases.
            backends["b"].running.store(false,Ordering::SeqCst);
            assert_eq!(registry.status(owner(2),Some("b")).unwrap(),InstanceStatus::Stopped);
            registry.tap(owner(1),Some("a"),1,1).unwrap(); registry.stop(owner(1),Some("a")).unwrap();
        }
    }
    #[test]
    fn changed_binding_and_failed_partial_start_fail_closed() {
        let roots=Roots::new();let (registry,backends)=fixture(vec![config(owner(1),"a",roots.create("a"),None),config(owner(1),"b",roots.create("b"),None)],limits(2,2));
        backends["a"].fail_start.store(true,Ordering::SeqCst);
        assert_eq!(registry.start(owner(1),Some("a")),Err(RegistryError::BackendFailed));
        assert_eq!(backends["a"].stops.load(Ordering::SeqCst),1);
        assert_eq!(registry.reserved_for_owner(owner(1)).unwrap(),ResourceBudget::default());
        registry.start(owner(1),Some("b")).unwrap();
        backends["b"].binding.lock().unwrap().authenticated=false;
        assert_eq!(registry.screenshot(owner(1),Some("b")),Err(RegistryError::AmbiguousBackend));
        assert_eq!(registry.stop(owner(1),Some("b")),Err(RegistryError::AmbiguousBackend));
        assert_eq!(backends["b"].stops.load(Ordering::SeqCst),0);
    }
    #[test]
    fn unexpectedly_running_stopped_slot_is_never_adopted_or_killed() {
        let roots=Roots::new();let (registry,backends)=fixture(vec![config(owner(1),"a",roots.create("a"),None),config(owner(1),"b",roots.create("b"),None)],limits(2,1));
        registry.start(owner(1),Some("a")).unwrap();
        backends["b"].running.store(true,Ordering::SeqCst); // not registry-launched
        assert_eq!(registry.start(owner(1),Some("b")),Err(RegistryError::AmbiguousBackend));
        assert_eq!(backends["b"].starts.load(Ordering::SeqCst),0);
        assert_eq!(backends["b"].stops.load(Ordering::SeqCst),0);
        assert_eq!(registry.reserved_for_owner(owner(1)).unwrap().ram_mib,SLOT.ram_mib*2);
        assert_eq!(registry.stop(owner(1),Some("a")),Err(RegistryError::AmbiguousBackend));
        assert_eq!(registry.stop(owner(1),Some("b")),Err(RegistryError::AmbiguousBackend));
        backends["b"].running.store(false,Ordering::SeqCst);
        assert_eq!(registry.status(owner(1),Some("b")).unwrap(),InstanceStatus::Stopped);
        registry.stop(owner(1),Some("a")).unwrap();
    }
    #[test]
    fn dynamic_port_may_not_claim_other_configured_port_and_unverified_auth_is_rejected() {
        let roots=Roots::new();let (registry,backends)=fixture(vec![config(owner(1),"a",roots.create("a"),None),config(owner(1),"b",roots.create("b"),Some(8554))],limits(2,2));
        backends["a"].binding.lock().unwrap().local_grpc_port=8554;
        assert_eq!(registry.start(owner(1),Some("a")),Err(RegistryError::AmbiguousBackend));
        assert_eq!(backends["a"].stops.load(Ordering::SeqCst),0);
        backends["a"].running.store(false,Ordering::SeqCst);
        assert_eq!(registry.status(owner(1),Some("a")).unwrap(),InstanceStatus::Stopped);
        backends["b"].binding.lock().unwrap().loopback_only=false;
        assert_eq!(registry.start(owner(1),Some("b")),Err(RegistryError::AmbiguousBackend));
        assert_eq!(registry.screenshot(owner(1),Some("b")),Err(RegistryError::AmbiguousBackend));
    }
    #[test]
    fn same_backend_pointer_and_already_running_factory_are_rejected() {
        let roots=Roots::new(); let shared=Mutex::new(None::<Arc<Fake>>);
        let factory=|spec:&ValidatedInstance|->Result<Arc<dyn InstanceBackend>,ControlError>{let mut slot=shared.lock().unwrap(); if let Some(backend)=slot.as_ref(){return Ok(backend.clone());}let backend=Arc::new(Fake::new(spec,1));*slot=Some(backend.clone());Ok(backend)};
        assert_eq!(SessionRegistry::new(limits(2,2),vec![config(owner(1),"a",roots.create("a"),None),config(owner(1),"b",roots.create("b"),None)],&factory).err(),Some(RegistryError::DuplicateBackend));
        let running_factory=|spec:&ValidatedInstance|->Result<Arc<dyn InstanceBackend>,ControlError>{let backend=Arc::new(Fake::new(spec,1));backend.running.store(true,Ordering::SeqCst);Ok(backend)};
        assert_eq!(SessionRegistry::new(limits(2,2),vec![config(owner(1),"c",roots.create("c"),None),config(owner(1),"d",roots.create("d"),None)],&running_factory).err(),Some(RegistryError::AmbiguousBackend));
    }
}
