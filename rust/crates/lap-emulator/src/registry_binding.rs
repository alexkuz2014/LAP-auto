//! Strict per-instance binding evidence, only for registry-created backends.
//! Official AOSP qemu-setup advertises avd.id, canonical avd.dir, grpc.port,
//! grpc.token, and per-process JWT discovery. No system-wide discovery scan.
use super::*;
use lap_session_registry::{InstanceId, LiveBinding, ValidatedInstance};
use ring::{hmac, rand::{SecureRandom, SystemRandom}};
use std::num::NonZeroU64;
use std::sync::OnceLock;

pub(super) struct RegistryIdentity {
    pub id: InstanceId,
    pub writable_root: PathBuf,
}
#[derive(Clone, PartialEq, Eq)]
pub(super) struct StrictEvidence {
    pub(super) pid: u32,
    writable_root: PathBuf,
    registration: PathBuf,
    jwks: PathBuf,
    port: u16,
    fingerprint: NonZeroU64,
}

fn path_eq(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    { a.as_os_str().to_string_lossy().to_lowercase() == b.as_os_str().to_string_lossy().to_lowercase() }
    #[cfg(not(windows))]
    { a == b }
}
fn canonical_ordinary_dir(path: &Path) -> Result<PathBuf, ControlError> {
    if !path.is_absolute() || path.components().any(|component| matches!(component, std::path::Component::ParentDir)) || !ordinary_metadata(path).is_some_and(|md| md.is_dir()) {
        return Err(err("Expected an ordinary absolute owned directory."));
    }
    fs::canonicalize(path).map_err(|_| err("Could not resolve the owned directory."))
}
fn bounded_text(path: &Path) -> Result<String, ControlError> {
    if !ordinary_metadata(path).is_some_and(|md| md.is_file() && md.len() <= MAX_REGISTRATION) {
        return Err(err("Unsafe or oversized owned registration."));
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)] {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    #[cfg(windows)] {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(winapi::um::winbase::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path).map_err(|_| err("Could not open owned registration."))?;
    let md = file.metadata().map_err(|_| err("Could not inspect owned registration."))?;
    if !md.is_file() || md.len() > MAX_REGISTRATION { return Err(err("Unsafe owned registration.")); }
    #[cfg(windows)] {
        use std::os::windows::fs::MetadataExt;
        if md.file_attributes() & 0x400 != 0 { return Err(err("Unsafe reparse-point registration.")); }
    }
    let mut text = String::new();
    file.take(MAX_REGISTRATION + 1).read_to_string(&mut text).map_err(|_| err("Could not read owned registration."))?;
    if text.len() as u64 > MAX_REGISTRATION { return Err(err("Oversized owned registration.")); }
    Ok(text)
}

/// Registry passes the exact writable `name.avd` directory; SDK's ANDROID_AVD_HOME
/// is its parent containing `name.ini`. Validate exact registration rather than
/// merely allowing any child within the parent. Do not copy or create an AVD.
pub(super) fn registry_config(instance: &ValidatedInstance, emulator_path: PathBuf, headless: bool) -> Result<(EmulatorConfig, EmulatorResources, RegistryIdentity), ControlError> {
    let writable_root = canonical_ordinary_dir(instance.avd_root())?;
    if !path_eq(&writable_root, instance.avd_root()) { return Err(err("Registry writable AVD path changed.")); }
    let parent = writable_root.parent().ok_or_else(|| err("Registry AVD has no registration parent."))?.to_path_buf();
    let resources = instance.resources();
    if resources.cpu_millicores % 1000 != 0 { return Err(err("Emulator CPU allocation must use whole guest cores.")); }
    let cpu_cores = u8::try_from(resources.cpu_millicores / 1000).map_err(|_| err("Guest CPU allocation is invalid."))?;
    let resources = EmulatorResources { memory_mb: resources.ram_mib, cpu_cores };
    resources.validate()?;
    let config = EmulatorConfig { emulator_path, avd_name: instance.avd_name().to_owned(), avd_root: Some(parent),
        grpc_port: instance.expected_grpc_port().unwrap_or(0), headless };
    let identity = RegistryIdentity { id: instance.id().clone(), writable_root };
    verify_registered_avd(&config, &identity)?;
    Ok((config, resources, identity))
}
pub(super) fn verify_registered_avd(config: &EmulatorConfig, identity: &RegistryIdentity) -> Result<(), ControlError> {
    if !valid_avd(&config.avd_name) { return Err(err("Invalid registry AVD name.")); }
    let parent = config.avd_root.as_ref().ok_or_else(|| err("Registry AVD registration parent is required."))?;
    let canonical_parent = canonical_ordinary_dir(parent)?;
    if !path_eq(parent, &canonical_parent) { return Err(err("Registry AVD registration parent changed.")); }
    let conventional_data = canonical_parent.join(format!("{}.avd", config.avd_name));
    let data = canonical_ordinary_dir(&conventional_data)?;
    if !path_eq(&data, &identity.writable_root) || !path_eq(&data, &conventional_data) {
        return Err(err("Registry AVD writable directory does not match the exact configured profile."));
    }
    let text = bounded_text(&canonical_parent.join(format!("{}.ini", config.avd_name)))?;
    let mut paths = text.lines().filter_map(|line| line.split_once('='))
        .filter(|(key,_)| key.trim() == "path").map(|(_,value)| PathBuf::from(value.trim()));
    let path = paths.next().ok_or_else(|| err("Registry AVD lacks an explicit writable path."))?;
    if paths.next().is_some() { return Err(err("Ambiguous registry AVD writable path.")); }
    let registered = canonical_ordinary_dir(&path)?;
    if !path_eq(&registered, &identity.writable_root) || !ordinary_metadata(&registered.join("config.ini")).is_some_and(|md| md.is_file()) {
        return Err(err("Registered AVD does not match the exact configured writable profile."));
    }
    Ok(())
}

pub(super) fn fingerprint(token: &[u8]) -> Result<NonZeroU64, ControlError> {
    // Keyed, process-local identifier: equal bearer tokens in this process
    // produce the same scope so the multi-instance registry rejects reuse.
    // It is not a raw token/hash suitable for linking across application runs.
    // Truncation collisions are conservatively rejected by the registry.
    static KEY: OnceLock<Option<hmac::Key>> = OnceLock::new();
    let key = KEY.get_or_init(|| {
        let mut bytes = [0u8; 32];
        SystemRandom::new().fill(&mut bytes).ok()?;
        let key = hmac::Key::new(hmac::HMAC_SHA256, &bytes);
        bytes.fill(0);
        Some(key)
    }).as_ref().ok_or_else(|| err("Could not create independent local auth-scope protection."))?;
    let tag = hmac::sign(key, token);
    let first: [u8; 8] = tag.as_ref()[..8].try_into().map_err(|_| err("Could not derive local auth scope."))?;
    NonZeroU64::new(u64::from_be_bytes(first)).ok_or_else(|| err("Could not derive nonzero local auth scope."))
}

fn filename_pid(name: &str) -> Option<u32> {
    let piece = name.strip_prefix("pid_")?.strip_suffix(".ini")?;
    let piece = piece.strip_suffix("_info").unwrap_or(piece);
    if piece.is_empty() || !piece.bytes().all(|c| c.is_ascii_digit()) { return None; }
    piece.parse().ok().filter(|pid| *pid != 0)
}
fn private_existing_dir(root: &Path, path: &Path) -> Result<PathBuf, ControlError> {
    let canonical = canonical_ordinary_dir(path)?;
    let relative = canonical.strip_prefix(root).map_err(|_| err("Registry discovery directory escaped the private root."))?;
    let mut walk = root.to_path_buf();
    for component in relative.components() {
        let std::path::Component::Normal(name) = component else { return Err(err("Unsafe registry discovery path.")); };
        walk.push(name);
        if !ordinary_metadata(&walk).is_some_and(|md| md.is_dir()) { return Err(err("Unsafe registry discovery directory.")); }
    }
    Ok(canonical)
}
fn parse_strict(text: &str, config: &EmulatorConfig, identity: &RegistryIdentity, root: &Path, record: &Path, pid: u32) -> Result<(Session, StrictEvidence), ControlError> {
    let mut fields = BTreeMap::new();
    for line in text.lines() {
        let Some((key,value)) = line.split_once('=') else { continue };
        if matches!(key, "avd.id" | "avd.dir" | "grpc.port" | "grpc.token" | "grpc.jwks" | "grpc.jwk_active")
            && fields.insert(key, value.trim()).is_some() { return Err(err("Ambiguous registry discovery metadata.")); }
    }
    if fields.get("avd.id").copied() != Some(config.avd_name.as_str()) { return Err(err("Registry advertisement AVD id mismatch.")); }
    let data = fields.get("avd.dir").map(Path::new).ok_or_else(|| err("SDK advertisement lacks canonical avd.dir; registry control refused."))?;
    let data = canonical_ordinary_dir(data)?;
    if !path_eq(&data, &identity.writable_root) { return Err(err("Registry advertisement AVD data root mismatch.")); }
    verify_registered_avd(config, identity)?;
    let port = fields.get("grpc.port").and_then(|v| v.parse::<u16>().ok()).filter(|p| *p != 0).ok_or_else(|| err("Invalid registry local gRPC port."))?;
    if config.grpc_port != 0 && config.grpc_port != port { return Err(err("Unexpected registry discovered local port.")); }
    let jwks = fields.get("grpc.jwks").map(Path::new).ok_or_else(|| err("Missing private registry JWT directory."))?;
    let jwks = private_existing_dir(root, jwks)?;
    // The documented SDK creates <discovery>/<emulator PID>/jwks/<unique dir>.
    // Reject a shared/other process JWK directory, not just paths under root.
    let record_parent = record.parent().ok_or_else(|| err("Invalid registry advertisement path."))?;
    let expected_jwk_parent = record_parent.join(pid.to_string()).join("jwks");
    if jwks.parent().is_none_or(|parent| !path_eq(parent, &expected_jwk_parent)) {
        return Err(err("Registry JWT directory does not belong to the advertised process."));
    }
    let active = fields.get("grpc.jwk_active").map(Path::new).ok_or_else(|| err("Registry advertisement lacks active JWK location."))?;
    if !active.is_absolute() || active.components().any(|component| matches!(component, std::path::Component::ParentDir))
        || active.file_name().is_none_or(|name| name != "active.jwk") || active.parent().and_then(|parent| fs::canonicalize(parent).ok()).is_none_or(|parent| !path_eq(&parent, &jwks)) {
        return Err(err("Registry active JWK location is outside the private process directory."));
    }
    match fs::symlink_metadata(active) {
        Ok(_) if !ordinary_metadata(active).is_some_and(|md| md.is_file()) => return Err(err("Unsafe active registry JWK path.")),
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(err("Could not inspect active registry JWK path.")),
        _ => {},
    }
    // The active JWK file itself may not be populated until a key is registered.
    // We never read or synthesize JWT keys; existing bearer auth is proven.
    let token = fields.get("grpc.token").filter(|v| (16..=512).contains(&v.len()) &&
        v.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/' | b'=' | b'_' | b'-')))
        .ok_or_else(|| err("Missing valid registry bearer authentication."))?;
    let auth_scope = fingerprint(token.as_bytes())?;
    let mut authorization = MetadataValue::<Ascii>::try_from(format!("Bearer {token}"))
        .map_err(|_| err("Invalid registry authentication metadata."))?;
    authorization.set_sensitive(true);
    Ok((Session { port, authorization, #[cfg(target_os = "linux")] listener:None, #[cfg(windows)] win_binding:None, #[cfg(windows)] registration_pid:Some(pid) }, StrictEvidence { pid, writable_root: data, registration: record.to_path_buf(), jwks, port, fingerprint: auth_scope }))
}

/// Only scan this invocation's private root (or its documented nested running
/// directory), and check the advertised PID against the retained OS child/job
/// before accepting fields. Never scan process tables or global SDK discovery.
pub(super) fn strict_registration(root: &Path, config: &EmulatorConfig, identity: &RegistryIdentity,
    mut owns_pid: impl FnMut(u32) -> Result<bool, ControlError>) -> Result<Option<(Session, StrictEvidence)>, ControlError> {
    let locations = [root.to_path_buf(), root.join("avd").join("running")];
    let mut candidate = None;
    for location in locations {
        match fs::symlink_metadata(&location) {
            Ok(_) => {},
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(err("Could not inspect private registry discovery directory.")),
        }
        let location = private_existing_dir(root, &location)?;
        for entry in fs::read_dir(&location).map_err(|_| err("Could not read private registry discovery directory."))? {
            let entry = entry.map_err(|_| err("Could not inspect registry discovery entry."))?;
            let Some(pid) = entry.file_name().to_str().and_then(filename_pid) else { continue; };
            if candidate.is_some() { return Err(err("More than one private registry advertisement; refusing ambiguity.")); }
            if !owns_pid(pid)? { return Err(err("Advertised emulator PID is not a proven live member of this owned launch.")); }
            let record = location.join(entry.file_name());
            let text = bounded_text(&record)?;
            candidate = Some(parse_strict(&text, config, identity, root, &record, pid)?);
        }
    }
    Ok(candidate)
}

pub(super) fn live_binding(config: &EmulatorConfig, identity: &RegistryIdentity, evidence: &StrictEvidence) -> Result<LiveBinding, ControlError> {
    // The actual advertised, verified live worker PID is unique while alive.
    // No OS credential, token, process handle or auth secret is exported.
    let process = NonZeroU64::new(u64::from(evidence.pid)).ok_or_else(|| err("Registry owned process identity unavailable."))?;
    Ok(LiveBinding { instance_id: identity.id.clone(), avd_name: config.avd_name.clone(),
        canonical_avd_root: evidence.writable_root.clone(), owned_process_instance: process,
        local_grpc_port: evidence.port, opaque_auth_scope: evidence.fingerprint,
        process_owned: true, loopback_only: true, authenticated: true })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, EmulatorConfig, RegistryIdentity, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(tmp.path()).unwrap();
        let parent = base.join("avd"); fs::create_dir(&parent).unwrap();
        let data = parent.join("Pixel_8.avd"); fs::create_dir(&data).unwrap();
        fs::write(data.join("config.ini"), "fixture=only\n").unwrap();
        fs::write(parent.join("Pixel_8.ini"), format!("path={}\n",data.display())).unwrap();
        let root = base.join("discovery"); fs::create_dir(&root).unwrap();
        let running = root.join("avd").join("running"); fs::create_dir_all(&running).unwrap();
        let jwks = running.join("1234").join("jwks").join("unique-fixture"); fs::create_dir_all(&jwks).unwrap();
        let config = EmulatorConfig { emulator_path: PathBuf::from("unused"), avd_name:"Pixel_8".into(),avd_root:Some(parent),grpc_port:0,headless:true };
        let identity = RegistryIdentity {id:InstanceId::parse("one").unwrap(), writable_root:data};
        let record = running.join("pid_1234.ini");
        fs::write(&record, registration_text(&identity.writable_root,&jwks,"FAKE_ONLY_0123456789012345",8554)).unwrap();
        (tmp,config,identity,root,record)
    }
    fn registration_text(data:&Path,jwks:&Path,token:&str,port:u16)->String {
        format!("avd.id=Pixel_8\navd.dir={}\ngrpc.port={}\ngrpc.token={}\ngrpc.jwks={}\ngrpc.jwk_active={}\n",data.display(),port,token,jwks.display(),jwks.join("active.jwk").display())
    }
    #[test]
    fn private_advertisement_requires_exact_pid_avd_and_auth_metadata() {
        let (_tmp,config,identity,root,record)=fixture();
        let (_,evidence)=strict_registration(&root,&config,&identity,|pid|Ok(pid==1234)).unwrap().unwrap();
        let binding=live_binding(&config,&identity,&evidence).unwrap();
        assert_eq!(binding.instance_id,identity.id); assert_eq!(binding.canonical_avd_root,identity.writable_root);
        assert_eq!(binding.local_grpc_port,8554); assert_eq!(binding.owned_process_instance.get(),1234);
        assert!(binding.authenticated && binding.loopback_only && binding.process_owned);
        assert!(strict_registration(&root,&config,&identity,|_|Ok(false)).is_err());
        let original=fs::read_to_string(&record).unwrap();
        for missing in ["avd.dir","grpc.jwks","grpc.jwk_active","grpc.token"] {
            let modified=original.lines().filter(|line| !line.starts_with(&format!("{missing}="))).collect::<Vec<_>>().join("\n");
            fs::write(&record,modified).unwrap();
            assert!(strict_registration(&root,&config,&identity,|_|Ok(true)).is_err());
        }
        fs::write(&record,format!("{original}avd.dir=LEAKME\n")).unwrap();
        let error=strict_registration(&root,&config,&identity,|_|Ok(true)).err().unwrap();
        assert!(!error.to_string().contains("LEAKME"));
    }
    #[test]
    fn wrong_registered_data_and_jwk_process_are_refused() {
        let (_tmp,config,identity,root,record)=fixture();
        let parent=config.avd_root.as_ref().unwrap();let other=parent.join("other.avd");fs::create_dir(&other).unwrap();fs::write(other.join("config.ini"),"fixture=only").unwrap();
        fs::write(parent.join("Pixel_8.ini"),format!("path={}\n",other.display())).unwrap();
        assert!(strict_registration(&root,&config,&identity,|_|Ok(true)).is_err());
        fs::write(parent.join("Pixel_8.ini"),format!("path={}\n",identity.writable_root.display())).unwrap();
        let wrong=record.parent().unwrap().join("5678").join("jwks").join("other");fs::create_dir_all(&wrong).unwrap();
        fs::write(&record,registration_text(&identity.writable_root,&wrong,"FAKE_ONLY_0123456789012345",8554)).unwrap();
        assert!(strict_registration(&root,&config,&identity,|_|Ok(true)).is_err());
    }
    #[test]
    fn multiple_private_records_are_never_selected_by_guessing() {
        let (_tmp,config,identity,root,record)=fixture();
        fs::copy(&record,root.join("pid_9999_info.ini")).unwrap();
        assert!(strict_registration(&root,&config,&identity,|_|Ok(true)).is_err());
    }
    #[test]
    fn auth_scope_is_consistent_for_same_token_and_distinct_for_different_tokens() {
        let first=fingerprint(b"FAKE_ONLY_AAAAAAAAAAAA").unwrap();
        assert_eq!(first,fingerprint(b"FAKE_ONLY_AAAAAAAAAAAA").unwrap());
        assert_ne!(first,fingerprint(b"FAKE_ONLY_BBBBBBBBBBBB").unwrap());
    }
    #[test]
    fn valid_registry_factory_creates_independent_stopped_backends_without_launch() {
        let (_tmp,config,identity,_,_)=fixture();
        let parent=config.avd_root.unwrap(); let other=parent.join("Other.avd"); fs::create_dir(&other).unwrap(); fs::write(other.join("config.ini"),"x").unwrap(); fs::write(parent.join("Other.ini"),format!("path={}\n",other.display())).unwrap();
        use lap_session_registry::{InstanceConfig, OwnerId, RegistryLimits, ResourceBudget, SessionRegistry, InstanceStatus};
        let owner=OwnerId::new(1).unwrap();
        let resources=ResourceBudget{ram_mib:3072,cpu_millicores:1000};
        let configs=vec![InstanceConfig{owner,id:"one".into(),avd_name:"Pixel_8".into(),avd_root:identity.writable_root,expected_grpc_port:None,resources},InstanceConfig{owner,id:"two".into(),avd_name:"Other".into(),avd_root:other,expected_grpc_port:None,resources}];
        let factory=ManagedEmulatorFactory{emulator_path:PathBuf::from("unused"),headless:true};
        let registry=SessionRegistry::new(RegistryLimits{max_slots:2,budget:ResourceBudget{ram_mib:6144,cpu_millicores:2000}},configs,&factory).unwrap();
        assert_eq!(registry.status(owner,Some("one")).unwrap(),InstanceStatus::Stopped);
        assert_eq!(registry.status(owner,Some("two")).unwrap(),InstanceStatus::Stopped);
    }
    #[test]
    fn constructor_rejects_noncanonical_registry_and_fractional_cpu() {
        let (_tmp,config,identity,_,_)=fixture();
        let parent=config.avd_root.unwrap(); let other=parent.join("Other.avd"); fs::create_dir(&other).unwrap(); fs::write(other.join("config.ini"),"x").unwrap(); fs::write(parent.join("Other.ini"),format!("path={}\n",other.display())).unwrap();
        use lap_session_registry::{InstanceConfig, OwnerId, RegistryLimits, ResourceBudget, SessionRegistry};
        let owner=OwnerId::new(1).unwrap();
        let resources=ResourceBudget{ram_mib:3072,cpu_millicores:1500};
        let configs=vec![InstanceConfig{owner,id:"one".into(),avd_name:"Pixel_8".into(),avd_root:identity.writable_root,expected_grpc_port:None,resources},InstanceConfig{owner,id:"two".into(),avd_name:"Other".into(),avd_root:other,expected_grpc_port:None,resources}];
        let factory=ManagedEmulatorFactory{emulator_path:PathBuf::from("unused"),headless:true};
        assert!(SessionRegistry::new(RegistryLimits{max_slots:2,budget:ResourceBudget{ram_mib:6144,cpu_millicores:3000}},configs,&factory).is_err());
    }
}
