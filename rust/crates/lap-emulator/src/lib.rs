//! Official Android Emulator gRPC control: no external ADB, guest shell,
//! account credentials, or arbitrary automation API.
//!
//! The SDK emulator's automatic gRPC endpoint binds to loopback and
//! uses both console-token and JWT authentication. Passing explicit `-grpc`
//! would instead bind all interfaces; we never pass it. The emulator writes
//! a fresh registration beneath the private per-launch discovery directory.
//! We accept only that registration (never a system-wide discovery scan), and
//! check both unauthenticated rejection and authorized status before control.
//! See AOSP qemu-setup.cpp, emu-master-dev, and android/android-grpc/docs.

#[cfg(not(windows))]
use command_group::{CommandGroup, GroupChild};
use lap_session_registry::{BackendFactory, InstanceBackend, LiveBinding, ValidatedInstance};
use lap_core::{Control, ControlError, ControlKey, Frame};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::future::Future;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};
use tempfile::TempDir;
use tonic::metadata::{Ascii, MetadataValue};
use tonic::transport::{Channel, Endpoint};
use tonic::{Code, Request, Status};

#[cfg(target_os = "linux")]
mod linux_listener;
mod registry_binding;
mod launch_diagnostic;
pub use launch_diagnostic::{StartupDiagnostic,StartupOutput};
use launch_diagnostic::Stage;
#[cfg(windows)]
mod windows_owned;
#[cfg(windows)]
mod windows_listener;
use registry_binding::{RegistryIdentity, StrictEvidence};

mod proto {
    tonic::include_proto!("android.emulation.control");
}
use proto::emulator_controller_client::EmulatorControllerClient;
use proto::{Empty, EmulatorStatus, Image, ImageFormat, KeyboardEvent, Touch, TouchEvent, VmRunState};

const MAX_FRAME: usize = 32 * 1024 * 1024;
const MAX_DIMENSION: u32 = 8192;
const START_TIMEOUT: Duration = Duration::from_secs(60);
const VISIBLE_START_GRACE: Duration = Duration::from_secs(2);
const STOP_TIMEOUT: Duration = Duration::from_secs(20);
const RPC_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_REGISTRATION: u64 = 65536;
const AVD_LIST_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_AVD_LIST: usize = 64 * 1024;
const MAX_AVD_COUNT: usize = 1024;

/// Existing, separately installed SDK emulator and persistent AVD.
#[derive(Clone, Debug)]
pub struct EmulatorConfig {
    pub emulator_path: PathBuf,
    pub avd_name: String,
    /// An explicitly selected persistent AVD directory, e.g. the app-owned
    /// LocalAppData/LAP-auto/avd. None uses the SDK's normal default location.
    pub avd_root: Option<PathBuf>,
    /// Expected discovered gRPC port, or zero to accept the private auto port.
    /// This does NOT control the host listener or enable an unauthenticated port.
    pub grpc_port: u16,
    /// Native-window mode permits local official Google UI login. The caller
    /// must suspend remote capture/control while a user is signing in.
    pub headless: bool,
}

/// Command-line rendering preference for the official, visible Android window.
/// These are requests to the emulator, not measurements of the active GPU.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VisibleGraphics {
    /// Let the SDK evaluate this host, AVD and driver. No forced hardware.
    #[default]
    Auto,
    /// Ask for the host graphics driver. Not an RTX/adapter selector.
    Host,
    /// Ask the SDK to select a compatible software rendering backend.
    Software,
}
impl VisibleGraphics {
    fn argument(self) -> &'static str {
        match self { Self::Auto => "auto", Self::Host => "host", Self::Software => "software" }
    }
}

/// Bounded guest resource request for an explicitly selected owned AVD.
/// These are official launch overrides, not a host reservation or guarantee.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EmulatorResources {
    pub memory_mb: u32,
    pub cpu_cores: u8,
}
impl EmulatorResources {
    pub fn validate(self) -> Result<(), ControlError> {
        // AOSP current main-common.c enforces up to 3 GiB minimum on modern
        // API/large profiles. LAP-auto accepts 3–8 GiB and 1–4 vCPU only.
        if !(3072..=8192).contains(&self.memory_mb) || self.memory_mb % 256 != 0 {
            return Err(err("Guest RAM must be 3072–8192 MiB in 256 MiB increments."));
        }
        if !(1..=4).contains(&self.cpu_cores) { return Err(err("Guest CPU cores must be from 1 to 4.")); }
        Ok(())
    }
}

/// A local process observation for the visible, single-AVD sign-in flow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisibleProcessStatus {
    /// The owned process/job is live; window visibility, guest boot and login are unknown.
    Running,
    /// No retained invocation to observe. This is not an observed exit.
    NotRunning,
    /// Entire owned process/job is gone. Code belongs to the launcher, not to
    /// the guest or necessarily the QEMU worker. Cause is intentionally unknown.
    Exited { launcher_exit_code: Option<i32> },
}

/// One owned emulator invocation. No global process matching or adoption.
pub struct ManagedEmulator {
    config: EmulatorConfig,
    visible_graphics: Option<VisibleGraphics>,
    resources: Option<EmulatorResources>,
    registry_identity: Option<RegistryIdentity>,
    owned: Mutex<Option<Owned>>,
    last_startup: Mutex<Option<StartupDiagnostic>>,
}

#[cfg(windows)]
#[derive(Clone,PartialEq,Eq)]
enum WindowOwner {
    Job(windows_owned::JobWitness),
    // Only unit fixtures use the test executable's own listener.
    #[cfg(test)]
    Fixture,
}
#[cfg(windows)]
impl WindowOwner {
    fn contains(&self,pid:u32)->Result<bool,ControlError>{
        match self {
            Self::Job(job)=>job.contains_live_pid(pid),
            #[cfg(test)]
            Self::Fixture=>Ok(pid==std::process::id()),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Session {
    port: u16,
    authorization: MetadataValue<Ascii>,
    #[cfg(target_os = "linux")]
    listener: Option<(u32, std::net::SocketAddr)>,
    #[cfg(windows)]
    win_binding: Option<(windows_listener::Binding,WindowOwner)>,
    #[cfg(windows)]
    registration_pid: Option<u32>,
}
impl Session {
    fn address(&self) -> std::net::SocketAddr {
        #[cfg(windows)]
        if let Some((binding,_))=&self.win_binding { return binding.addr; }
        #[cfg(target_os = "linux")]
        if let Some((_,addr)) = self.listener { return addr; }
        std::net::SocketAddr::new(std::net::Ipv6Addr::LOCALHOST.into(),self.port)
    }
    fn checked_address(&self) -> Result<std::net::SocketAddr,ControlError> {
        #[cfg(target_os = "linux")]
        {
            let (pid,addr)=self.listener.ok_or_else(||err("Missing owned emulator loopback binding."))?;
            if linux_listener::find(pid,self.port)?!=Some(addr) {
                return Err(err("Owned emulator loopback binding changed."));
            }
        }
        #[cfg(windows)]
        {
            let (binding,owner)=self.win_binding.as_ref().ok_or_else(||err("Missing owned Windows emulator loopback binding."))?;
            let pid=self.registration_pid.ok_or_else(||err("Missing owned Windows emulator registration PID."))?;
            if !owner.contains(pid)? || windows_listener::find(self.port,|member|owner.contains(member))?!=Some(*binding) {
                return Err(err("Owned Windows emulator loopback binding changed."));
            }
        }
        Ok(self.address())
    }
    fn pin_listener(self,child:&OwnedChild)->Result<Option<Self>,ControlError>{
        #[cfg(target_os = "linux")]
        {
            let mut session=self;
            let OwnedChild::Group {child,..}=child;
            let pid=child.id();
            let Some(addr)=linux_listener::find(pid,session.port)? else {return Ok(None);};
            session.listener=Some((pid,addr));
            Ok(Some(session))
        }
        #[cfg(windows)]
        {
            let mut session=self;
            let OwnedChild::WindowsJob(child)=child;
            let owner=WindowOwner::Job(child.witness());
            let pid=session.registration_pid.ok_or_else(||err("Missing owned Windows emulator registration PID."))?;
            if !owner.contains(pid)? {return Err(err("Private Windows registration is not from the owned emulator."));}
            let Some(binding)=windows_listener::find(session.port,|member|owner.contains(member))? else {return Ok(None);};
            session.win_binding=Some((binding,owner));
            Ok(Some(session))
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        { let _=child; Ok(Some(self)) }
    }
}

enum OwnedChild {
    #[cfg(not(windows))]
    Group { child: GroupChild, strict: bool },
    #[cfg(windows)]
    WindowsJob(windows_owned::WindowsOwnedChild),
}
impl OwnedChild {
    fn exited(&mut self) -> Result<bool, ControlError> {
        match self {
            #[cfg(not(windows))]
            Self::Group { child, strict } => {
                let leader_exited = child.try_wait().map_err(|_| err("Could not check the owned emulator process."))?.is_some();
                // For Unix strict mode never assume a reaped leader proves its
                // whole group is gone. Query group existence only; if it still
                // exists, refuse to signal a potentially reused numeric group.
                #[cfg(unix)]
                if *strict && leader_exited {
                    let leader = i32::try_from(child.id()).map_err(|_| err("Invalid owned process identifier."))?;
                    if leader <= 0 { return Err(err("Invalid owned process identifier.")); }
                    // SAFETY: signal 0 checks existence; it sends no signal.
                    let result = unsafe { libc::kill(-leader, 0) };
                    if result == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH) {
                        return Err(err("Owned emulator group exit is unconfirmed after leader exit."));
                    }
                }
                #[cfg(not(unix))] let _ = strict;
                Ok(leader_exited)
            }
            #[cfg(windows)] Self::WindowsJob(child) => child.is_exited(),
        }
    }
    fn owns_advertised_pid(&mut self, pid: u32) -> Result<bool, ControlError> {
        if pid == 0 || self.exited()? { return Ok(false); }
        match self {
            // On Unix launcher normally execs the QEMU worker. Require exact
            // retained live child; refuse an unverified descendant/PID reuse.
            #[cfg(not(windows))]
            Self::Group { child, .. } => Ok(child.id() == pid),
            #[cfg(windows)] Self::WindowsJob(child) => child.contains_live_pid(pid),
        }
    }
    fn startup_diagnostic(&mut self, stage: Stage) -> StartupDiagnostic {
        #[cfg(windows)]
        match self { Self::WindowsJob(child) => {
            if child.is_exited().unwrap_or(false) { child.capture.wait_for_drain(); }
            StartupDiagnostic::new(stage,child.launcher_exit_code(),Some(&child.capture))
        }}
        #[cfg(not(windows))]
        match self { Self::Group { child, .. } => StartupDiagnostic::new(stage,child.try_wait().ok().flatten().and_then(|s|s.code()),None) }
    }
    fn launcher_exit_code(&mut self) -> Option<i32> {
        match self {
            #[cfg(windows)] Self::WindowsJob(child) => child.launcher_exit_code(),
            #[cfg(not(windows))] Self::Group { child, .. } => child.try_wait().ok().flatten().and_then(|s| s.code()),
        }
    }
    fn stop_classifying(&self) {
        #[cfg(windows)]
        match self { Self::WindowsJob(child) => child.capture.stop_classifying() }
    }
    fn terminate_and_wait(&mut self) -> Result<(), ControlError> {
        if self.exited()? { return Ok(()); }
        match self {
            #[cfg(not(windows))]
            Self::Group { child, strict } => {
                let strict = *strict;
                if child.kill().is_err() && child.try_wait().map_err(|_| err("Could not check the owned emulator process."))?.is_none() {
                    return Err(err("Could not terminate the owned emulator process group."));
                }
                if !strict { child.wait().map_err(|_| err("Could not reap the owned emulator process group."))?; return Ok(()); }
            }
            #[cfg(windows)] Self::WindowsJob(child) => return child.terminate_and_wait(STOP_TIMEOUT),
        }
        // Bounded check; do not claim a strict group drained until proven.
        let deadline = Instant::now() + STOP_TIMEOUT;
        while Instant::now() < deadline {
            if self.exited()? { return Ok(()); }
            thread::sleep(Duration::from_millis(100));
        }
        Err(err("Owned emulator process group exit is unconfirmed."))
    }
}
struct Owned {
    child: OwnedChild,
    _discovery: TempDir,
    session: Option<Session>,
    registry_evidence: Option<StrictEvidence>,
    strict: bool,
    visible_only: bool,
    exited: bool,
}

fn err(message: &'static str) -> ControlError {
    ControlError::new(message)
}

fn rpc_error(status: Status) -> ControlError {
    // Never echo server messages, metadata, token, or screen bytes.
    ControlError::new(format!("Emulator gRPC request failed ({:?}).", status.code()))
}

fn valid_avd(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
}

fn private_discovery() -> Result<TempDir, ControlError> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("lap-emulator-");
    // Windows's per-user LocalAppData inherits the account's private ACL.
    // Never create registration directories in a shared Windows temp root.
    #[cfg(windows)]
    let directory = {
        let local = std::env::var_os("LOCALAPPDATA").ok_or_else(|| err("A private Windows LocalAppData directory is required."))?;
        let local = PathBuf::from(local);
        if !local.is_absolute() || !local.is_dir() {
            return Err(err("A private Windows LocalAppData directory is required."));
        }
        builder.tempdir_in(local)
    };
    #[cfg(not(windows))]
    let directory = builder.tempdir();
    let directory = directory.map_err(|_| err("Could not create a private emulator discovery directory."))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700))
            .map_err(|_| err("Could not protect the emulator discovery directory."))?;
    }
    Ok(directory)
}

// AOSP ConfigDirs::getDiscoveryDirectory uses LOCALAPPDATA/Temp/avd/running on Windows.
// The folder only belongs to this launch. Never enumerate the user's ordinary Temp/avd directory.
#[cfg(windows)]
fn windows_discovery_root(private_base:&Path,headless:bool)->Result<PathBuf,ControlError> {
    if !headless {return Ok(private_base.to_path_buf());}
    let private_temp=private_base.join("Temp");
    // Refuse to reuse a pre-existing directory, including a junction.
    fs::create_dir(&private_temp).map_err(|_|err("Could not prepare private Android runtime directory."))?;
    Ok(private_temp)
}
#[cfg(windows)]
fn owned_windows_discovery_root(private_base:&Path,headless:bool)->Result<PathBuf,ControlError>{
    if !headless{return Ok(private_base.to_path_buf());}
    let root=private_base.join("Temp");
    let metadata=fs::symlink_metadata(&root).map_err(|_|err("Private Windows runtime directory disappeared."))?;
    if !metadata.file_type().is_dir() || fs::canonicalize(&root).ok().as_deref()!=Some(root.as_path()){
        return Err(err("Private Windows runtime directory changed."));
    }
    Ok(root)
}
#[cfg(windows)]
fn windows_child_discovery(command:&mut Command,root:&Path,headless:bool)->Result<(),ControlError> {
    if headless {
        let parent=root.parent().filter(|_|root.file_name().is_some_and(|s|s=="Temp"))
            .ok_or_else(||err("Private Android runtime parent missing."))?;
        command.env("LOCALAPPDATA",parent);
    }
    Ok(())
}
fn sensitive_env_name(key: &OsStr) -> bool {
    let key = key.to_string_lossy().to_ascii_uppercase();
    key.contains("BOT_TOKEN") || key.contains("ALLOWED_USER_IDS") || key.contains("TELEGRAM") || key.contains("TRACKER_API_KEY")
        || key == "TG_TOKEN" || key == "TG_BOT_ID"
}

/// Resolve an explicit SDK executable, or a bare basename through absolute
/// PATH directories only. Never invoke a shell or implicitly search the cwd.
fn validated_executable(path: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    let candidate = match path.extension() {
        None => path.with_extension("exe"),
        Some(ext) if ext.eq_ignore_ascii_case("exe") => path.to_path_buf(),
        _ => return None, // Never invoke .bat/.cmd through a shell.
    };
    #[cfg(not(windows))]
    let candidate = path.to_path_buf();
    let resolved = fs::canonicalize(candidate).ok()?;
    let metadata = fs::metadata(&resolved).ok()?;
    if !resolved.is_absolute() || !metadata.is_file() { return None; }
    #[cfg(windows)]
    if !resolved.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe")) { return None; }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 { return None; }
    }
    Some(resolved)
}

fn resolve_executable_with_path(path: &Path, search_path: Option<&OsStr>) -> Result<PathBuf, ControlError> {
    let found = if path.file_name().is_some_and(|name| path.as_os_str() == name) {
        search_path.into_iter().flat_map(std::env::split_paths)
            .filter(|directory| directory.is_absolute() && directory.is_dir())
            .find_map(|directory| validated_executable(&directory.join(path)))
    } else {
        // A path containing directory components is explicit, never PATH lookup.
        validated_executable(path)
    };
    found.ok_or_else(|| err("Existing SDK emulator executable was not found. Configure its path or add its SDK directory to PATH."))
}

fn resolve_executable(path: &Path) -> Result<PathBuf, ControlError> {
    let search_path = std::env::var_os("PATH");
    resolve_executable_with_path(path, search_path.as_deref())
}

fn remove_sensitive_env(command: &mut Command) {
    for (key, _) in std::env::vars_os() {
        if sensitive_env_name(&key) { command.env_remove(key); }
    }
}

fn ordinary_metadata(path: &Path) -> Option<fs::Metadata> {
    let md = fs::symlink_metadata(path).ok()?;
    if md.file_type().is_symlink() { return None; }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if md.file_attributes() & 0x400 != 0 { return None; } // reparse points, incl. junctions
    }
    Some(md)
}

fn resolve_avd_root(root: Option<&Path>) -> Result<Option<PathBuf>, ControlError> {
    root.map(|root| {
        if !root.is_absolute() || !ordinary_metadata(root).is_some_and(|md| md.is_dir()) {
            return Err(err("An existing absolute AVD directory is required."));
        }
        fs::canonicalize(root).map_err(|_| err("Could not resolve the selected AVD directory."))
    }).transpose()
}

fn avd_in_root(root: &Path, name: &str) -> bool {
    if !valid_avd(name) { return false; }
    let registration = root.join(format!("{name}.ini"));
    if !ordinary_metadata(&registration).is_some_and(|md| md.is_file() && md.len() <= MAX_REGISTRATION) { return false; }
    let Ok(file) = fs::File::open(registration) else { return false };
    let mut text = String::new();
    if file.take(MAX_REGISTRATION + 1).read_to_string(&mut text).is_err() || text.len() as u64 > MAX_REGISTRATION { return false; }
    let mut paths = text.lines().filter_map(|line| line.split_once('='))
        .filter(|(key,_)| key.trim() == "path").map(|(_,value)| PathBuf::from(value.trim()));
    let Some(path) = paths.next() else { return false };
    if paths.next().is_some() || !path.is_absolute() || !ordinary_metadata(&path).is_some_and(|md| md.is_dir()) { return false; }
    let Ok(path) = fs::canonicalize(path) else { return false };
    // Refuse the SDK's fallback to an unrelated default AVD with the same
    // name if our explicit directory is absent, incomplete or redirects.
    path != root && path.starts_with(root) && ordinary_metadata(&path.join("config.ini")).is_some_and(|md| md.is_file())
}

fn avd_list_command(executable: &Path, avd_root: Option<&Path>) -> Command {
    let mut command = Command::new(executable);
    // Official SDK read-only listing, which does not boot any AVD:
    // https://developer.android.com/studio/run/emulator-commandline
    command.arg("-list-avds")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    remove_sensitive_env(&mut command);
    #[cfg(windows)] { use std::os::windows::process::CommandExt; command.creation_flags(0x08000000); }
    if let Some(root) = avd_root { command.env("ANDROID_AVD_HOME", root); }
    command
}

fn parse_avd_list(bytes: &[u8]) -> Result<Vec<String>, ControlError> {
    if bytes.len() > MAX_AVD_LIST { return Err(err("SDK AVD list exceeded the output limit.")); }
    let output = std::str::from_utf8(bytes).map_err(|_| err("SDK returned an invalid AVD list."))?;
    let mut names = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for name in output.lines() {
        if !valid_avd(name) || !seen.insert(name) || names.len() >= MAX_AVD_COUNT {
            return Err(err("SDK returned an invalid or ambiguous AVD list."));
        }
        names.push(name.to_owned());
    }
    Ok(names)
}

/// List existing SDK AVD names without starting an emulator. This is a
/// synchronous, bounded local operation; no network, ADB, or guest data.
/// Run it off the GUI thread to keep the interface responsive.
pub fn list_avds(emulator_path: &Path) -> Result<Vec<String>, ControlError> {
    list_avds_in(emulator_path, None)
}

/// Listing restricted to an explicitly selected persistent AVD directory.
/// The environment override is child-only; no process-global changes.
pub fn list_avds_in(emulator_path: &Path, avd_root: Option<&Path>) -> Result<Vec<String>, ControlError> {
    let executable = resolve_executable(emulator_path)?;
    let avd_root = resolve_avd_root(avd_root)?;
    // A separate runtime also permits calls from an existing Tokio runtime.
    thread::Builder::new().name("lap-avd-list".into()).spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()
            .map_err(|_| err("Could not create the SDK listing worker."))?;
        runtime.block_on(async move {
            use tokio::io::AsyncReadExt;
            let mut command = tokio::process::Command::from(avd_list_command(&executable, avd_root.as_deref()));
            command.kill_on_drop(true);
            let mut child = command.spawn().map_err(|_| err("Could not start SDK AVD listing."))?;
            let mut stdout = child.stdout.take().ok_or_else(|| err("Could not read SDK AVD listing."))?
                .take((MAX_AVD_LIST + 1) as u64);
            // Bound reading and process exit together. A timed-out or malformed
            // result drops (and kills) only this command's owned child.
            tokio::time::timeout(AVD_LIST_TIMEOUT, async {
                let mut bytes = Vec::new();
                stdout.read_to_end(&mut bytes).await.map_err(|_| err("Could not read SDK AVD listing."))?;
                if bytes.len() > MAX_AVD_LIST { return Err(err("SDK AVD list exceeded the output limit.")); }
                let status = child.wait().await.map_err(|_| err("Could not check SDK AVD listing."))?;
                if !status.success() { return Err(err("SDK AVD listing failed.")); }
                let mut names = parse_avd_list(&bytes)?;
                if let Some(root) = avd_root.as_deref() { names.retain(|name| avd_in_root(root, name)); }
                Ok(names)
            }).await.map_err(|_| err("SDK AVD listing timed out."))?
        })
    }).map_err(|_| err("Could not start the SDK listing worker."))?
        .join().map_err(|_| err("The SDK listing worker failed."))?
}

fn append_resource_args(command:&mut Command,resources:EmulatorResources) -> Result<(),ControlError> {
    resources.validate()?;
    // Official AOSP Android Emulator cmdline-options.h and main-common.c:
    // -memory sets guest RAM in MB, -cores sets guest vCPU count.
    command.arg("-memory").arg(resources.memory_mb.to_string()).arg("-cores").arg(resources.cpu_cores.to_string());
    Ok(())
}

const STRICT_ENV: &[&str] = &["SYSTEMROOT", "WINDIR", "TEMP", "TMP", "USERPROFILE", "LOCALAPPDATA", "APPDATA", "PROGRAMDATA", "PROGRAMFILES", "PROGRAMFILES(X86)", "PATHEXT", "PATH", "USERNAME", "USERDOMAIN", "COMSPEC", "HOME", "USER", "LANG", "LC_ALL", "TZ", "DISPLAY", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "XAUTHORITY", "XDG_CACHE_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "ANDROID_HOME", "ANDROID_SDK_ROOT", "ANDROID_AVD_HOME", "ANDROID_EMULATOR_DISCOVERY_DIR", "ANDROID_USER_HOME", "ANDROID_EMULATOR_HOME", "ANDROID_SDK_HOME"];
fn strict_env_name(name: &OsStr) -> bool {
    name.to_str().is_some_and(|name| STRICT_ENV.contains(&name.to_ascii_uppercase().as_str()))
}
// AOSP ConfigDirs checks ANDROID_HOME/SDK_ROOT before the launcher's
// directory. Pin the verified selected Windows SDK, never a stale external
// Android Studio environment. Do not change the host or AVD.
#[cfg(windows)]
fn pin_selected_windows_sdk(command:&mut Command,executable:&Path)->Result<(),ControlError>{
    let Some(package)=executable.parent().filter(|p|p.file_name().is_some_and(|n|n.eq_ignore_ascii_case("emulator"))) else {return Ok(());};
    if !executable.file_name().is_some_and(|n|n.eq_ignore_ascii_case("emulator.exe")){return Ok(());}
    let root=package.parent().ok_or_else(||err("Selected Android SDK root is unavailable."))?;
    if !ordinary_metadata(root).is_some_and(|m|m.is_dir()) || !ordinary_metadata(&root.join("platform-tools")).is_some_and(|m|m.is_dir()) || !ordinary_metadata(&root.join("platform-tools/source.properties")).is_some_and(|m|m.is_file()) {
        return Err(err("Selected official Windows SDK lacks the required Platform-Tools package. Repair SDK prerequisites without recreating the AVD."));
    }
    use std::os::windows::ffi::{OsStrExt,OsStringExt};
    use std::path::{Component,Prefix};
    // For ordinary local drive paths, only strip the Win32 verbatim prefix
    // after proving that the short DOS spelling resolves to the same root.
    let normal=if matches!(root.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::VerbatimDisk(_))) {
        let units:Vec<_>=root.as_os_str().encode_wide().collect();
        let prefix:Vec<_>=OsStr::new("\\\\?\\").encode_wide().collect();
        if units.starts_with(&prefix) && units.len()<248 {
            let normal=PathBuf::from(std::ffi::OsString::from_wide(&units[prefix.len()..]));
            (fs::canonicalize(&normal).ok().as_deref()==Some(root)).then_some(normal)
        }else{None}
    }else{None};
    let selected=normal.as_deref().unwrap_or(root);
    let stale:Vec<_>=command.get_envs().filter(|(k,_)|k.eq_ignore_ascii_case("ANDROID_HOME")||k.eq_ignore_ascii_case("ANDROID_SDK_ROOT")).map(|(k,_)|k.to_owned()).collect();
    for key in stale {command.env_remove(key);}
    command.env("ANDROID_HOME",selected).env("ANDROID_SDK_ROOT",selected);
    Ok(())
}
fn strict_environment(command: &mut Command, executable: &Path, discovery: &Path, parent: Option<&Path>) -> Result<(), ControlError> {
    command.env_clear();
    for (key,value) in std::env::vars_os() {
        // Preserve default SDK AVD location variables only for an existing
        // manually selected SDK without an explicit AVD root.
        if strict_env_name(&key) && !key.eq_ignore_ascii_case("ANDROID_EMULATOR_DISCOVERY_DIR")
            && !(parent.is_some() && ["ANDROID_AVD_HOME","ANDROID_USER_HOME","ANDROID_EMULATOR_HOME","ANDROID_SDK_HOME"].iter().any(|name|key.eq_ignore_ascii_case(name))) { command.env(key,value); }
    }
    if let Some(parent)=parent { command.env("ANDROID_AVD_HOME",parent); }
    #[cfg(windows)]
    pin_selected_windows_sdk(command,executable)?;
    command.env("ANDROID_EMULATOR_DISCOVERY_DIR",discovery);
    command.current_dir(executable.parent().ok_or_else(|| err("SDK executable has no directory."))?);
    Ok(())
}

// AOSP ConfigDirs.cpp (emu-master-dev) chooses XDG_RUNTIME_DIR on Linux
// and writes <root>/avd/running. Some SDK versions honour the dedicated
// override as well. In headless mode set *both* on the child only, never the
// user's session or visible Android login window. The same 0700 owned root
// is read by find_registration; there is still no host-wide discovery scan.
fn private_discovery_env(command: &mut Command, discovery: &Path, headless: bool) {
    command.env("ANDROID_EMULATOR_DISCOVERY_DIR", discovery);
    #[cfg(target_os = "linux")]
    if headless { command.env("XDG_RUNTIME_DIR", discovery); }
    #[cfg(not(target_os = "linux"))]
    let _ = headless;
}

fn emulator_command(config: &EmulatorConfig, executable: &Path, discovery: &Path, avd_root: Option<&Path>) -> Command {
    let mut command = Command::new(executable);
    command.args(["-avd", config.avd_name.as_str(), "-grpc-use-token", "-grpc-use-jwt"]);
    // Do NOT pass -grpc: AOSP qemu-setup.cpp switches to [::] if specified.
    // No -wipe-data or snapshot overrides: retain the user's existing AVD data.
    if config.headless {
        command.arg("-no-window");
    }
    private_discovery_env(&mut command,discovery,config.headless);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    remove_sensitive_env(&mut command);
    if let Some(root) = avd_root { command.env("ANDROID_AVD_HOME", root); }
    command
}

/// The discovery file contains private credentials; no Debug/Display of them.
fn parse_registration(text: &str, config: &EmulatorConfig, root: &Path) -> Result<Session, ControlError> {
    let mut fields = BTreeMap::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        // Reject duplicate relevant keys rather than silently choose one.
        if matches!(key, "avd.id" | "grpc.port" | "grpc.token" | "grpc.jwks")
            && fields.insert(key, value.trim()).is_some()
        {
            return Err(err("Ambiguous emulator registration."));
        }
    }
    if fields.get("avd.id").copied() != Some(config.avd_name.as_str()) {
        return Err(err("Emulator registration does not match the requested AVD."));
    }
    let port = fields.get("grpc.port").and_then(|v| v.parse::<u16>().ok())
        .filter(|p| *p != 0).ok_or_else(|| err("The emulator did not register a valid gRPC port."))?;
    if config.grpc_port != 0 && config.grpc_port != port {
        return Err(err("The discovered gRPC port does not match the configured expected port."));
    }
    // Require JWT configuration in addition to the documented bearer-token
    // compatibility mechanism. Never downgrade to a tokenless endpoint.
    let jwks = fields.get("grpc.jwks").map(Path::new).filter(|p| p.is_absolute() && p.starts_with(root))
        .ok_or_else(|| err("The emulator did not register private JWT discovery."))?;
    if jwks.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err(err("Invalid emulator JWT discovery path."));
    }
    let token = fields.get("grpc.token").filter(|v| (16..=512).contains(&v.len()) &&
        v.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/' | b'=' | b'_' | b'-')))
        .ok_or_else(|| err("The emulator did not register a valid authentication token."))?;
    let mut authorization = MetadataValue::<Ascii>::try_from(format!("Bearer {token}"))
        .map_err(|_| err("Invalid emulator authentication metadata."))?;
    authorization.set_sensitive(true);
    Ok(Session { port, authorization, #[cfg(target_os = "linux")] listener: None, #[cfg(windows)] win_binding:None, #[cfg(windows)] registration_pid:None })
}

fn registration_filename(name: &str) -> bool {
    let Some(name) = name.strip_prefix("pid_") else { return false };
    let Some(pid) = name.strip_suffix(".ini") else { return false };
    let pid = pid.strip_suffix("_info").unwrap_or(pid);
    pid.parse::<u32>().is_ok_and(|pid| pid != 0)
        && !pid.is_empty() && pid.bytes().all(|c| c.is_ascii_digit())
}

fn find_registration(root: &Path, config: &EmulatorConfig) -> Result<Option<Session>, ControlError> {
    // Both SDK advertisement spellings exist. The override root is private,
    // created for this invocation; no ~/.android or global host search.
    let locations = [root.to_path_buf(), root.join("avd").join("running")];
    let mut record = None;
    for location in locations {
        let md = match fs::symlink_metadata(&location) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(err("Could not read the private emulator discovery directory.")),
        };
        if !md.file_type().is_dir() || !fs::canonicalize(&location).is_ok_and(|p| p.starts_with(root)) {
            return Err(err("Unsafe emulator discovery directory."));
        }
        let entries = fs::read_dir(&location).map_err(|_| err("Could not read the private emulator discovery directory."))?;
        for entry in entries {
            let entry = entry.map_err(|_| err("Could not read emulator registration."))?;
            if !entry.file_name().to_str().is_some_and(registration_filename) { continue; }
            if record.is_some() { return Err(err("More than one emulator produced a private registration.")); }
            let md = fs::symlink_metadata(entry.path()).map_err(|_| err("Could not validate emulator registration."))?;
            if !md.file_type().is_file() || md.len() > MAX_REGISTRATION {
                return Err(err("Unsafe emulator registration file."));
            }
            let file = fs::File::open(entry.path()).map_err(|_| err("Could not open emulator registration."))?;
            let mut text = String::new();
            file.take(MAX_REGISTRATION + 1).read_to_string(&mut text).map_err(|_| err("Could not read emulator registration."))?;
            if text.len() as u64 > MAX_REGISTRATION { return Err(err("Oversized emulator registration.")); }
            let session=parse_registration(&text,config,root)?;
            #[cfg(windows)]
            let session={
                let name=entry.file_name();
                let n=name.to_str().and_then(|n|n.strip_prefix("pid_")).and_then(|n|n.strip_suffix(".ini")).ok_or_else(||err("Invalid private Windows registration name."))?;
                let pid=n.strip_suffix("_info").unwrap_or(n).parse::<u32>().ok().filter(|n|*n!=0).ok_or_else(||err("Invalid private Windows registration PID."))?;
                Session {registration_pid:Some(pid),..session}
            };
            record=Some(session);
        }
    }
    Ok(record)
}

struct Rpc {
    client: EmulatorControllerClient<Channel>,
    auth: MetadataValue<Ascii>,
    #[cfg(windows)]
    session: Session,
}

impl Rpc {
    fn request<T>(&self, body: T) -> Result<Request<T>,ControlError> {
        // On Windows recheck the same listener/PID against the retained Job
        // immediately before *each* credential-bearing RPC, not just connect.
        #[cfg(windows)]
        self.session.checked_address()?;
        let mut req = Request::new(body);
        req.set_timeout(RPC_TIMEOUT);
        req.metadata_mut().insert("authorization", self.auth.clone());
        Ok(req)
    }
    async fn status(&mut self) -> Result<EmulatorStatus, ControlError> {
        let req = self.request(Empty {})?;
        self.client.get_status(req).await.map(|r| r.into_inner()).map_err(rpc_error)
    }
    async fn prove_auth(&mut self) -> Result<(), ControlError> {
        #[cfg(windows)]
        self.session.checked_address()?;
        let mut req = Request::new(Empty {});
        req.set_timeout(RPC_TIMEOUT);
        match self.client.get_status(req).await {
            Err(status) if matches!(status.code(), Code::Unauthenticated | Code::PermissionDenied) => (),
            _ => return Err(err("Emulator gRPC authentication was not verified; refusing control.")),
        }
        self.status().await?;
        Ok(())
    }
    async fn image(&mut self) -> Result<(Frame, bool), ControlError> {
        let req = self.request(ImageFormat { format: 0, display: 0, width: 0, height: 0, ..Default::default() })?;
        let image = self.client.get_screenshot(req).await.map_err(rpc_error)?.into_inner();
        frame_from_image(image)
    }
    async fn touch(&mut self, x: u32, y: u32, pressure: i32) -> Result<(), ControlError> {
        let req = self.request(TouchEvent { touches: vec![Touch { x: x as i32, y: y as i32, identifier: 0, pressure }], display: 0 })?;
        self.client.send_touch(req).await.map(|_| ()).map_err(rpc_error)
    }
    async fn tap(&mut self, x: u32, y: u32) -> Result<(), ControlError> {
        let (frame, can_touch) = self.image().await?;
        verify_touch(&frame, can_touch, &[(x,y)])?;
        let down = self.touch(x,y,1).await;
        if down.is_ok() { tokio::time::sleep(Duration::from_millis(40)).await; }
        let up = self.touch(x,y,0).await; // release even if ACK was uncertain
        down.and(up)
    }
    async fn swipe(&mut self, x1: u32, y1: u32, x2: u32, y2: u32, duration_ms: u32) -> Result<(), ControlError> {
        let (frame, can_touch) = self.image().await?;
        verify_touch(&frame, can_touch, &[(x1,y1),(x2,y2)])?;
        let steps = (duration_ms / 50).clamp(1,60);
        let mut last = (x1,y1);
        let mut result = self.touch(x1,y1,1).await;
        for i in 1..=steps {
            if result.is_err() { break; }
            tokio::time::sleep(Duration::from_millis(u64::from(duration_ms / steps))).await;
            last = (interpolate(x1,x2,i,steps), interpolate(y1,y2,i,steps));
            result = self.touch(last.0,last.1,1).await;
        }
        let up = self.touch(last.0,last.1,0).await;
        result.and(up)
    }
    async fn key(&mut self, key: ControlKey) -> Result<(), ControlError> {
        // Verified AOSP GoBack/GoHome named key mappings, keypress=2.
        let key = match key { ControlKey::Back => "GoBack", ControlKey::Home => "GoHome" };
        let req = self.request(KeyboardEvent { event_type: 2, key: key.to_string(), ..Default::default() })?;
        self.client.send_key(req).await.map(|_| ()).map_err(rpc_error)
    }
    async fn shutdown(&mut self) -> Result<(), ControlError> {
        let req = self.request(VmRunState { state: 5 })?; // AOSP SHUTDOWN, not TERMINATE.
        self.client.set_vm_state(req).await.map(|_| ()).map_err(rpc_error)
    }
}

fn run_rpc<T, F, Fut>(session: Session, action: F) -> Result<T, ControlError>
where
    T: Send + 'static,
    F: FnOnce(Rpc) -> Fut + Send + 'static,
    Fut: Future<Output = Result<T, ControlError>> + 'static,
{
    run_rpc_with_deadline(session, action, None)
}

/// During startup the total deadline includes both connection and auth RPCs.
/// Ordinary device operations keep their existing per-RPC bounds.
fn run_rpc_with_deadline<T, F, Fut>(session: Session, action: F, deadline: Option<Instant>) -> Result<T, ControlError>
where
    T: Send + 'static,
    F: FnOnce(Rpc) -> Fut + Send + 'static,
    Fut: Future<Output = Result<T, ControlError>> + 'static,
{
    // Calls may originate from a GUI, Telegram or another Tokio runtime. Run
    // the local gRPC client on a bounded, separate current-thread runtime.
    thread::Builder::new().name("lap-emulator-rpc".into()).spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()
            .map_err(|_| err("Could not create the local gRPC runtime."))?;
        let request = async move {
            let endpoint = Endpoint::from_shared(format!("http://{}", session.checked_address()?))
                .map_err(|_| err("Invalid local gRPC endpoint."))?
                .connect_timeout(RPC_TIMEOUT).timeout(RPC_TIMEOUT);
            let channel = endpoint.connect().await.map_err(|_| err("Could not connect to the authenticated loopback emulator gRPC endpoint."))?;
            let client = EmulatorControllerClient::new(channel).max_decoding_message_size(MAX_FRAME);
            action(Rpc { client, auth: session.authorization.clone(), #[cfg(windows)] session }).await
        };
        match deadline {
            Some(deadline) => rt.block_on(async move {
                tokio::time::timeout_at(tokio::time::Instant::from_std(deadline),request).await
                    .map_err(|_|err("Authenticated emulator startup deadline elapsed."))?
            }),
            None => rt.block_on(request),
        }
    }).map_err(|_| err("Could not start the local gRPC worker."))?
        .join().map_err(|_| err("The local gRPC worker failed."))?
}

/// AOSP publishes the private registration before its gRPC socket is
/// necessarily accepting connections. Probe only the selected literal loopback
/// endpoint without sending credentials or application bytes. Retry refusal/
/// timeout only within the original startup deadline; any RPC/auth rejection
/// after the listener opens is final and never reinterpreted as a boot race.
fn startup_listener_ready(session:&Session,deadline:Instant)->Result<bool,ControlError> {
    use std::net::TcpStream;
    let remaining=deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero(){return Ok(false);}
    let address=session.address();
    match TcpStream::connect_timeout(&address,remaining.min(Duration::from_millis(500))) {
        Ok(_) => Ok(true),
        Err(e) if matches!(e.kind(),std::io::ErrorKind::ConnectionRefused|std::io::ErrorKind::TimedOut) => Ok(false),
        Err(_) => Err(err("Could not probe the private loopback emulator listener.")),
    }
}

fn png_dimensions(data: &[u8]) -> Result<(u32, u32), ControlError> {
    const PNG_HEADER: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
    const PNG_END: &[u8] = b"\0\0\0\0IEND\xaeB`\x82";
    if data.len() < 45 || data.len() > MAX_FRAME || !data.starts_with(PNG_HEADER) || !data.ends_with(PNG_END) {
        return Err(err("Emulator did not return a bounded complete PNG screenshot."));
    }
    let w = u32::from_be_bytes(data[16..20].try_into().unwrap());
    let h = u32::from_be_bytes(data[20..24].try_into().unwrap());
    if w == 0 || h == 0 || w > MAX_DIMENSION || h > MAX_DIMENSION {
        return Err(err("Emulator screenshot dimensions are invalid."));
    }
    Ok((w, h))
}

fn frame_from_image(image: Image) -> Result<(Frame, bool), ControlError> {
    let (width, height) = png_dimensions(&image.image)?;
    let format = image.format.ok_or_else(|| err("Missing emulator image format."))?;
    if format.format != 0 || format.display != 0 || (format.width != 0 && format.width != width) || (format.height != 0 && format.height != height) {
        return Err(err("Unexpected emulator screenshot format or dimensions."));
    }
    // Screenshot is rotated, but touch events use natural panel coordinates.
    // Until real-device orientation mapping is verified, allow only a known
    // unrotated, unfolded display. Rotated screenshots remain read-only.
    let can_touch = format.rotation.is_some_and(|rotation| rotation.rotation == 0)
        && format.folded_display.is_none();
    Ok((Frame { png: image.image, width, height }, can_touch))
}

fn verify_touch(frame: &Frame, can_touch: bool, points: &[(u32,u32)]) -> Result<(), ControlError> {
    if !can_touch { return Err(err("Touch requires a verified unrotated, unfolded display.")); }
    if points.iter().any(|(x,y)| *x >= frame.width || *y >= frame.height) {
        return Err(err("Touch coordinate is outside the current display."));
    }
    Ok(())
}

fn interpolate(from: u32, to: u32, step: u32, steps: u32) -> u32 {
    (i64::from(from) + (i64::from(to) - i64::from(from)) * i64::from(step) / i64::from(steps)) as u32
}

impl Owned {
    fn has_exited(&mut self) -> Result<bool, ControlError> {
        if !self.exited {
            self.exited = self.child.exited()?;
        }
        Ok(self.exited)
    }
    fn kill_owned(&mut self) -> Result<(), ControlError> {
        if !self.has_exited()? {
            self.child.terminate_and_wait()?;
            self.exited = true;
        }
        Ok(())
    }
    fn close(&mut self) -> Result<(), ControlError> {
        if self.has_exited()? { return Ok(()); }
        if let Some(session) = self.session.clone() {
            // A shutdown RPC can be interrupted when the server exits. Use the
            // process handle to verify exit rather than the RPC receipt alone.
            #[cfg(windows)]
            if session.checked_address().is_err() {
                self.session=None;
                self.kill_owned()?;
                return Err(err("Owned Windows listener changed; stopped only the retained job. Graceful save was not confirmed."));
            }
            #[cfg(windows)]
            if std::env::var("GITHUB_ACTIONS").as_deref()==Ok("true") && std::env::var("LAP_DISPOSABLE_BOOT_CI").as_deref()==Ok("1") {
                let OwnedChild::WindowsJob(child)=&self.child;
                println!("LAP_QA_MEMBER_PRE {:?}",child.qa_categories());
            }
            let _ = run_rpc(session, |mut rpc| async move { rpc.shutdown().await });
            let deadline = Instant::now() + STOP_TIMEOUT;
            while Instant::now() < deadline {
                if self.has_exited()? { return Ok(()); }
                #[cfg(windows)]
                if std::env::var("GITHUB_ACTIONS").as_deref()==Ok("true") && std::env::var("LAP_DISPOSABLE_BOOT_CI").as_deref()==Ok("1") && (deadline.saturating_duration_since(Instant::now()).as_millis()%5000)<120 {
                    let OwnedChild::WindowsJob(child)=&self.child;
                    println!("LAP_QA_MEMBER_STOP elapsed_ms={} {:?}",STOP_TIMEOUT.saturating_sub(deadline.saturating_duration_since(Instant::now())).as_millis(),child.qa_categories());
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
        self.kill_owned()?;
        Err(err("The owned emulator stopped forcefully; graceful save was not confirmed."))
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.exited {
            // A strict drop has no opportunity to revalidate the advertisement;
            // use only retained process/job cleanup, never stale gRPC shutdown.
            if self.strict { self.session = None; }
            let _ = self.close();
        }
    }
}

impl ManagedEmulator {
    pub fn new(config: EmulatorConfig) -> Result<Self, ControlError> {
        if config.emulator_path.as_os_str().is_empty() || !valid_avd(&config.avd_name)
            || config.avd_root.as_ref().is_some_and(|root| !root.is_absolute()) {
            return Err(err("An existing SDK emulator path and valid AVD name are required."));
        }
        // Construction does not inspect the host or execute the emulator.
        Ok(Self { config, visible_graphics: None, resources: None, registry_identity: None, owned: Mutex::new(None), last_startup: Mutex::new(None) })
    }
    /// Override graphics for a single local sign-in launch only. No I/O,
    /// AVD rewrite, restart, snapshot change or automatic fallback/retry.
    pub fn with_visible_graphics(mut self, graphics: VisibleGraphics) -> Self {
        self.visible_graphics = Some(graphics);
        self
    }
    fn launch_command(&self, executable: &Path, discovery: &Path, avd_root: Option<&Path>) -> Command {
        let mut command = emulator_command(&self.config, executable, discovery, avd_root);
        if !self.config.headless && self.registry_identity.is_none() {
            if let Some(graphics) = self.visible_graphics {
                command.args(["-gpu", graphics.argument()]);
            }
        }
        command
    }
    /// Configure fixed, validated per-AVD resource overrides without any I/O.
    pub fn new_with_resources(config:EmulatorConfig,resources:EmulatorResources)->Result<Self,ControlError>{
        resources.validate()?;
        let mut emulator=Self::new(config)?;
        emulator.resources=Some(resources);
        Ok(emulator)
    }
    /// Construct a registry backend bound to an exact existing writable AVD.
    /// No launch, network, guest access or login occurs during construction.
    pub fn new_for_instance(emulator_path: PathBuf, instance: &ValidatedInstance, headless: bool) -> Result<Self, ControlError> {
        let (config, resources, identity) = registry_binding::registry_config(instance, emulator_path, headless)?;
        let mut emulator = Self::new_with_resources(config, resources)?;
        emulator.registry_identity = Some(identity);
        Ok(emulator)
    }
    /// Check only our retained process handle. Does not connect to gRPC,
    /// observe the guest, read a screenshot, or send an input event.
    /// If the launcher exits, retire ownership; the Windows job's kill-on-drop
    /// guard handles any remaining owned worker, rather than adopting it by PID.
    pub fn is_owned_running(&self) -> Result<bool, ControlError> {
        let mut state = self.lock()?;
        let running = match state.as_mut() {
            Some(owned) => !owned.has_exited()?,
            None => false,
        };
        if !running { *state = None; }
        Ok(running)
    }
    /// One explicit local status check. No gRPC, guest input/output, polling,
    /// forced shutdown, or discovery. Retire only a conclusively exited job.
    pub fn visible_process_status(&self) -> Result<VisibleProcessStatus, ControlError> {
        if self.config.headless || self.registry_identity.is_some() {
            return Err(err("Visible process status requires a local visible session."));
        }
        let mut state = self.lock()?;
        let Some(owned) = state.as_mut() else { return Ok(VisibleProcessStatus::NotRunning); };
        if !owned.visible_only { return Err(err("Not a visible-only local session.")); }
        if !owned.has_exited()? { return Ok(VisibleProcessStatus::Running); }
        let launcher_exit_code = owned.child.launcher_exit_code();
        // Process liveness after the short grace does not imply guest boot.
        // On nonzero exit retain only the observed owned typed diagnostic.
        if launcher_exit_code.is_some_and(|code|code!=0) {
            let diagnostic=owned.child.startup_diagnostic(Stage::ProcessExit);
            if let Ok(mut last)=self.last_startup.lock(){*last=Some(diagnostic);}
        }
        *state = None;
        Ok(VisibleProcessStatus::Exited { launcher_exit_code })
    }
    /// Last failed launch, containing only enum-derived guidance and an optional
    /// launcher exit code. A new successful launch clears the previous result.
    pub fn startup_diagnostic(&self) -> Option<StartupDiagnostic> {
        self.last_startup.lock().ok().and_then(|value|*value)
    }
    fn lock(&self) -> Result<MutexGuard<'_, Option<Owned>>, ControlError> {
        self.owned.lock().map_err(|_| err("Emulator control state is unavailable."))
    }
    fn session(&self, owned: &mut Option<Owned>) -> Result<Session, ControlError> {
        let owned = owned.as_mut().ok_or_else(|| err("Start the owned emulator first."))?;
        if owned.has_exited()? { return Err(err("The owned emulator has exited.")); }
        if owned.visible_only {return Err(err("Visible Android is for local sign-in only; gRPC/capture/control is disabled."));}
        let original = owned.session.clone().ok_or_else(|| err("The owned emulator does not have a verified authenticated session."))?;
        #[cfg(windows)]
        original.checked_address()?;
        if let Some(identity) = &self.registry_identity {
            let root = fs::canonicalize(owned._discovery.path()).map_err(|_| err("Could not resolve the owned registry discovery directory."))?;
            #[cfg(windows)]
            let root=owned_windows_discovery_root(&root,self.config.headless)?;
            let (current, evidence) = registry_binding::strict_registration(&root, &self.config, identity, |pid| owned.child.owns_advertised_pid(pid))?
                .ok_or_else(|| err("Private registry advertisement is no longer available."))?;
            if owned.registry_evidence.as_ref() != Some(&evidence) || current.port != original.port {
                return Err(err("Owned registry binding changed; refusing control."));
            }
            #[cfg(target_os = "linux")]
            let current=Session {listener:original.listener,..current};
            #[cfg(windows)]
            let current=Session {win_binding:original.win_binding.clone(),..current};
            run_rpc(current.clone(), |mut rpc| async move { rpc.prove_auth().await })?;
            if owned.has_exited()? || !owned.child.owns_advertised_pid(evidence.pid)? { return Err(err("The owned registry worker exited during verification.")); }
            return Ok(current);
        }
        #[cfg(windows)]
        {
            let root=fs::canonicalize(owned._discovery.path()).map_err(|_|err("Could not resolve the private Windows discovery directory."))?;
            let root=owned_windows_discovery_root(&root,self.config.headless)?;
            let current=find_registration(&root,&self.config)?.ok_or_else(||err("Private Windows registration disappeared."))?;
            if current.port!=original.port || current.authorization!=original.authorization || current.registration_pid!=original.registration_pid {
                return Err(err("Private Windows registration changed; refusing control."));
            }
        }
        Ok(original)
    }
}

impl ManagedEmulator {
    fn start_owned(&self, phase:&mut Stage, diagnostic:&mut Option<StartupDiagnostic>) -> Result<(), ControlError> {
        let mut state = self.lock()?;
        if let Some(owned) = state.as_mut() {
            if !owned.has_exited()? && (owned.session.is_some() || owned.visible_only) {
                if self.registry_identity.is_some() || (cfg!(windows) && !owned.visible_only) { self.session(&mut state)?; }
                return Ok(());
            }
            if !owned.has_exited()? { owned.close()?; }
            *state = None;
        }
        if let Some(identity) = &self.registry_identity { registry_binding::verify_registered_avd(&self.config, identity)?; }
        let executable = resolve_executable(&self.config.emulator_path)?;
        let avd_root = resolve_avd_root(self.config.avd_root.as_deref())?;
        if avd_root.as_deref().is_some_and(|root| !avd_in_root(root, &self.config.avd_name)) {
            return Err(err("The selected AVD is not registered in the configured AVD directory."));
        }
        let discovery = private_discovery()?;
        let root = fs::canonicalize(discovery.path()).map_err(|_| err("Could not resolve the private emulator discovery directory."))?;
        #[cfg(windows)]
        let root = windows_discovery_root(&root,self.config.headless)?;
        let mut command = self.launch_command(&executable, &root, avd_root.as_deref());
        // A/B diagnostic on a disposable hosted AOSP only. This is not a
        // supported disabling switch and is never a product recommendation.
        #[cfg(windows)]
        if std::env::var("GITHUB_ACTIONS").as_deref()==Ok("true") && std::env::var("LAP_DISPOSABLE_BOOT_CI").as_deref()==Ok("1") && self.config.headless && self.config.avd_name=="LAP_Smoke" {
            let missing=root.join("qa-absent-adb.exe");
            if fs::symlink_metadata(&missing).is_ok(){return Err(err("Expected deliberately absent diagnostic path."));}
            command.arg("-adb-path").arg(missing);
        }
        if let Some(resources)=self.resources { append_resource_args(&mut command,resources)?; }
        let strict = self.registry_identity.is_some();
        // A visible single-instance sign-in is deliberately local-only. It
        // still requests protected private gRPC defaults, never explicit -grpc;
        // we do not discover or connect to its endpoint until headless restart.
        let visible_only = !strict && !self.config.headless;
        if strict && avd_root.is_none() { return Err(err("Registry AVD parent is required.")); }
        if strict || cfg!(windows) { strict_environment(&mut command,&executable,&root,avd_root.as_deref())?; }
        private_discovery_env(&mut command,&root,self.config.headless);
        #[cfg(windows)]
        windows_child_discovery(&mut command,&root,self.config.headless)?;
        *phase=Stage::Spawn;
        // Both Windows modes must retain the complete native Job, not only
        // the launcher handle. CREATE_NO_WINDOW suppresses the console, not
        // the emulator's GUI; the -no-window flag above controls that.
        #[cfg(windows)]
        let child = OwnedChild::WindowsJob(windows_owned::WindowsOwnedChild::spawn(&command,strict)?);
        #[cfg(not(windows))]
        let child = OwnedChild::Group { child: command.group_spawn().map_err(|_| err("Could not launch the configured SDK emulator."))?, strict };
        // Keep the handle as soon as spawn succeeds. If startup and cleanup
        // both fail, retain ownership so registry cannot falsely release the slot.
        *state = Some(Owned { child, _discovery: discovery, session: None, registry_evidence: None, strict, visible_only, exited: false });
        let owned = state.as_mut().ok_or_else(|| err("Owned emulator state unavailable."))?;
        let result = self.await_startup(owned,&root,phase,START_TIMEOUT,VISIBLE_START_GRACE);
        if result.is_err() {
            // Capture the process's own exit code BEFORE shutdown; otherwise
            // our cleanup termination code would falsely be reported as cause.
            if owned.has_exited().unwrap_or(false) { *phase=Stage::ProcessExit; }
            *diagnostic=Some(owned.child.startup_diagnostic(*phase));
            owned.session = None;
            let _ = owned.close();
            if owned.exited { *state = None; }
        } else if !owned.visible_only {
            owned.child.stop_classifying();
        }
        // Visible process grace is not boot. Keep the bounded startup
        // classifier active until its own byte/time limits; never store text.
        result
    }
    fn await_startup(&self, owned:&mut Owned, root:&Path, phase:&mut Stage, timeout:Duration, visible_grace:Duration) -> Result<(),ControlError> {
            *phase=Stage::Discovery;
            if owned.visible_only {
                *phase=Stage::VisibleStartup;
                // No TCP connection, guest command, capture or gRPC capability
                // verification is needed for an official manual sign-in window.
                let deadline = Instant::now()+visible_grace;
                loop {
                    if owned.has_exited()? { *phase=Stage::ProcessExit; return Err(err("The owned visible emulator exited during startup.")); }
                    if Instant::now()>=deadline {return Ok(());}
                    thread::sleep(Duration::from_millis(100));
                }
            }
            let deadline = Instant::now() + timeout;
            let mut first:Option<(Session,Option<StrictEvidence>)>=None;
            #[cfg(windows)]
            let mut first_win_binding=None;
            while Instant::now() < deadline {
                if owned.has_exited()? { *phase=Stage::ProcessExit;return Err(err("The owned emulator exited before authenticated startup.")); }
                let candidate = if let Some(identity) = &self.registry_identity {
                    registry_binding::strict_registration(root, &self.config, identity, |pid| owned.child.owns_advertised_pid(pid))?.map(|(session,evidence)| (session, Some(evidence)))
                } else { find_registration(root, &self.config)?.map(|session| (session,None)) };
                if let Some((session,evidence)) = candidate {
                    *phase=Stage::Auth;
                    if let Some((original,original_evidence))=&first {
                        if original!=&session || original_evidence!=&evidence {return Err(err("The private registration changed while waiting for the listener."));}
                    }else{first=Some((session.clone(),evidence.clone()));}
                    let Some(session)=session.pin_listener(&owned.child)? else {
                        #[cfg(windows)]
                        if first_win_binding.is_some(){return Err(err("Private Windows listener disappeared during startup."));}
                        thread::sleep(Duration::from_millis(200).min(deadline.saturating_duration_since(Instant::now())));
                        continue;
                    };
                    #[cfg(windows)]
                    {
                        let binding=session.win_binding.as_ref().map(|(binding,_)|*binding).ok_or_else(||err("Private Windows binding unavailable."))?;
                        if first_win_binding.is_some_and(|previous|previous!=binding){return Err(err("Private Windows listener changed during startup."));}
                        first_win_binding=Some(binding);
                    }
                    if !startup_listener_ready(&session,deadline)? {
                        thread::sleep(Duration::from_millis(200).min(deadline.saturating_duration_since(Instant::now())));
                        continue;
                    }
                    run_rpc_with_deadline(session.clone(), |mut rpc| async move { rpc.prove_auth().await },Some(deadline))?;
                    if owned.has_exited()? { *phase=Stage::ProcessExit;return Err(err("The owned emulator exited during authenticated startup.")); }
                    #[cfg(windows)]
                    session.checked_address()?;
                    if let Some(ref evidence) = evidence {
                        if !owned.child.owns_advertised_pid(evidence.pid)? { *phase=Stage::ProcessExit;return Err(err("The owned registry worker exited during authenticated startup.")); }
                    }
                    owned.session = Some(session);
                    owned.registry_evidence = evidence;
                    return Ok(());
                } else if first.is_some() {
                    return Err(err("The private registration disappeared while waiting for the listener."));
                }
                thread::sleep(Duration::from_millis(200).min(deadline.saturating_duration_since(Instant::now())));
            }
            if first.is_some(){Err(err("The private loopback emulator listener did not become reachable before the startup deadline."))}
            else {Err(err("The emulator did not publish an authenticated private discovery record. This SDK version may not support private discovery."))}
    }

}

impl Control for ManagedEmulator {
    fn start(&self) -> Result<(), ControlError> {
        let mut phase=Stage::Preflight;
        let mut diagnostic=None;
        match self.start_owned(&mut phase,&mut diagnostic) {
            Ok(()) => {if let Ok(mut last)=self.last_startup.lock(){*last=None;} Ok(())},
            Err(error) => {
                let diag=diagnostic.unwrap_or_else(||StartupDiagnostic::new(phase,None,None));
                if let Ok(mut last)=self.last_startup.lock(){*last=Some(diag);}
                // Existing internal errors are already static or gRPC code-only.
                let exit=diag.exit_code().map(|code|format!("; launcher exit {code}")).unwrap_or_default();
                Err(ControlError::new(format!("{} {} [{}{}]", error.message(),diag.message(),diag.code(),exit)))
            }
        }
    }

    fn status(&self) -> Result<String, ControlError> {
        let mut state = self.lock()?;
        if state.is_none() { return Ok("stopped".to_string()); }
        if state.as_mut().unwrap().has_exited()? { *state = None; return Ok("stopped".to_string()); }
        if state.as_ref().is_some_and(|owned|owned.visible_only){return Ok("visible".into());}
        let session = self.session(&mut state)?;
        let status = run_rpc(session, |mut rpc| async move { rpc.status().await })?;
        Ok(if status.booted { "ready" } else { "booting" }.to_string())
    }

    fn screenshot(&self) -> Result<Frame, ControlError> {
        let mut state = self.lock()?;
        run_rpc(self.session(&mut state)?, |mut rpc| async move { rpc.image().await.map(|(frame, _)| frame) })
    }

    fn tap(&self, x: u32, y: u32) -> Result<(), ControlError> {
        let mut state = self.lock()?;
        run_rpc(self.session(&mut state)?, move |mut rpc| async move { rpc.tap(x, y).await })
    }

    fn swipe(&self, x1: u32, y1: u32, x2: u32, y2: u32, duration_ms: u32) -> Result<(), ControlError> {
        if !(1..=10000).contains(&duration_ms) { return Err(err("Swipe duration must be from 1 to 10000 milliseconds.")); }
        let mut state = self.lock()?;
        run_rpc(self.session(&mut state)?, move |mut rpc| async move { rpc.swipe(x1, y1, x2, y2, duration_ms).await })
    }

    fn key(&self, key: ControlKey) -> Result<(), ControlError> {
        let mut state = self.lock()?;
        run_rpc(self.session(&mut state)?, move |mut rpc| async move { rpc.key(key).await })
    }

    fn stop(&self) -> Result<(), ControlError> {
        let mut state = self.lock()?;
        if state.is_none() { return Ok(()); }
        // A visible sign-in intentionally has no authenticated control session.
        // Force-killing it on a normal mode switch can lose recently saved Google
        // sign-in state. The user must close the official window normally first;
        // only a proved-empty owned job may be released/replaced. Drop still
        // retains kill-on-close ownership for unexpected application exit.
        if let Some(owned)=state.as_mut().filter(|owned|owned.visible_only) {
            if owned.has_exited()? { *state=None;return Ok(()); }
            return Err(err("Закройте официальное окно Android обычным способом, дождитесь его завершения и нажмите повторно. Принудительное завершение может потерять данные входа."));
        }
        // Strict graceful shutdown is permitted only with a freshly verified
        // owned binding; otherwise terminate the retained child/job directly.
        if (self.registry_identity.is_some() || cfg!(windows)) && self.session(&mut state).is_err() {
            if let Some(owned) = state.as_mut() { owned.session = None; }
        }
        let Some(owned) = state.as_mut() else { return Ok(()) };
        let result = owned.close();
        if owned.exited { *state = None; }
        result
    }
}

impl InstanceBackend for ManagedEmulator {
    fn is_owned_process_running(&self) -> Result<bool, ControlError> { self.is_owned_running() }
    fn live_binding(&self) -> Result<LiveBinding, ControlError> {
        let identity = self.registry_identity.as_ref().ok_or_else(|| err("Registry requires a strictly configured owned emulator."))?;
        let mut state = self.lock()?;
        self.session(&mut state)?;
        let evidence = state.as_ref().and_then(|owned| owned.registry_evidence.as_ref()).ok_or_else(|| err("Registry authenticated binding evidence unavailable."))?;
        registry_binding::live_binding(&self.config, identity, evidence)
    }
}

/// Factory for the owner-approved registry configuration; never launches an
/// emulator or contacts an endpoint during construction.
pub struct ManagedEmulatorFactory { pub emulator_path: PathBuf, pub headless: bool }
impl BackendFactory for ManagedEmulatorFactory {
    fn create(&self, instance: &ValidatedInstance) -> Result<Arc<dyn InstanceBackend>, ControlError> {
        Ok(Arc::new(ManagedEmulator::new_for_instance(self.emulator_path.clone(), instance, self.headless)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> EmulatorConfig { EmulatorConfig { emulator_path: PathBuf::from("unused"), avd_name: "Pixel_8".into(), avd_root: None, grpc_port: 0, headless: true } }
    fn registration(root: &Path) -> String {
        format!("avd.id=Pixel_8\ngrpc.port=8554\ngrpc.jwks={}\ngrpc.token=FAKE_ONLY_0123456789012345\n", root.join("jwks").display())
    }
    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        v.extend_from_slice(&w.to_be_bytes()); v.extend_from_slice(&h.to_be_bytes());
        v.extend_from_slice(&[0; 9]); v.extend_from_slice(b"\0\0\0\0IEND\xaeB`\x82"); v
    }
    fn image(rotation: Option<i32>) -> Image {
        Image { image: png(480,854), format: Some(ImageFormat { format:0, width:480, height:854, rotation:rotation.map(|rotation| proto::Rotation { rotation }), ..Default::default() }), ..Default::default() }
    }

    #[test]
    #[ignore]
    fn private_live_process_fixture(){
        let Some(root)=std::env::var_os("ANDROID_EMULATOR_DISCOVERY_DIR").map(PathBuf::from).filter(|p|p.join("lap-live-fixture.marker").is_file()) else{return};
        let deadline=Instant::now()+Duration::from_secs(8);
        while Instant::now()<deadline && !root.join("lap-live-fixture.closed").is_file() {
            if root.join("lap-live-fixture.nonzero").is_file() {
                use std::io::Write;
                eprintln!("PANIC: Broken AVD system path. Check your ANDROID_SDK_ROOT value [FAKE_PRIVATE_PATH]!");
                std::io::stderr().flush().unwrap();std::process::exit(23);
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn fixture_owned(visible_only:bool)->Owned {
        let discovery=private_discovery().unwrap();
        fs::write(discovery.path().join("lap-live-fixture.marker"),b"fixture only").unwrap();
        let mut command=Command::new(std::env::current_exe().unwrap());
        command.args(["--ignored","--exact","tests::private_live_process_fixture","--nocapture"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        // Match production: Windows canonicalization uses a verbatim path prefix.
        let root=fs::canonicalize(discovery.path()).unwrap();
        strict_environment(&mut command,&std::env::current_exe().unwrap(),&root,None).unwrap();
        #[cfg(windows)]
        let child=OwnedChild::WindowsJob(windows_owned::WindowsOwnedChild::spawn(&command,false).unwrap());
        #[cfg(not(windows))]
        let child=OwnedChild::Group{child:command.group_spawn().unwrap(),strict:false};
        Owned{child,_discovery:discovery,session:None,registry_evidence:None,strict:false,visible_only,exited:false}
    }

    #[test]
    fn visible_manual_login_does_not_require_discovery_but_controls_remain_denied(){
        let mut c=config();c.headless=false;
        let service=ManagedEmulator::new(c).unwrap();let mut owned=fixture_owned(true);
        let root=fs::canonicalize(owned._discovery.path()).unwrap();
        let mut stage=Stage::Preflight;
        service.await_startup(&mut owned,&root,&mut stage,Duration::from_millis(5),Duration::from_millis(200)).unwrap();
        assert_eq!(stage,Stage::VisibleStartup);
        assert!(owned.session.is_none());
        assert!(find_registration(&root,&service.config).unwrap().is_none());
        *service.lock().unwrap()=Some(owned);
        assert!(service.is_owned_running().unwrap());
        assert_eq!(service.status().unwrap(),"visible");
        service.start().unwrap(); // same owned visible window, never relaunch or authenticate
        assert!(service.screenshot().is_err());assert!(service.tap(1,1).is_err());assert!(service.swipe(1,1,2,2,20).is_err());assert!(service.key(ControlKey::Back).is_err());
        // A regular mode switch must never kill a local sign-in session.
        assert!(service.stop().is_err());assert!(service.is_owned_running().unwrap());
        fs::write(root.join("lap-live-fixture.closed"),b"fixture normal close").unwrap();
        let deadline=Instant::now()+Duration::from_secs(5);
        while service.is_owned_running().unwrap(){assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(25));}
        service.stop().unwrap(); // normal-close proof permits explicit headless restart
    }

    #[test]
    fn visible_status_reports_post_grace_exit_once_without_guessing_why() {
        for (marker, code) in [("lap-live-fixture.closed", 0), ("lap-live-fixture.nonzero", 23)] {
            let mut cfg = config(); cfg.headless = false;
            let service = ManagedEmulator::new(cfg).unwrap();
            assert_eq!(service.visible_process_status().unwrap(), VisibleProcessStatus::NotRunning);
            let mut owned = fixture_owned(true);
            let root = fs::canonicalize(owned._discovery.path()).unwrap();
            let mut stage = Stage::Preflight;
            service.await_startup(&mut owned, &root, &mut stage, Duration::from_secs(5), Duration::from_millis(200)).unwrap();
            *service.lock().unwrap() = Some(owned);
            assert_eq!(service.visible_process_status().unwrap(), VisibleProcessStatus::Running);
            assert!(service.screenshot().is_err());
            fs::write(root.join(marker), b"offline fixture").unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                match service.visible_process_status().unwrap() {
                    VisibleProcessStatus::Running => {
                        assert!(Instant::now() < deadline);
                        thread::sleep(Duration::from_millis(25));
                    }
                    result => {
                        assert_eq!(result, VisibleProcessStatus::Exited { launcher_exit_code: Some(code) });
                        break;
                    }
                }
            }
            assert_eq!(service.visible_process_status().unwrap(), VisibleProcessStatus::NotRunning);
            if code==0{assert!(service.startup_diagnostic().is_none());}
            #[cfg(windows)]
            if code!=0{
                let diag=service.startup_diagnostic().unwrap();assert_eq!(diag.code(),"emu_sdk_root");
                assert_eq!(diag.output_state(),StartupOutput::Classified);assert!(!format!("{diag:?} {}",diag.message()).contains("FAKE_PRIVATE_PATH"));
            }
        }
        assert!(ManagedEmulator::new(config()).unwrap().visible_process_status().is_err());
    }

    #[test]
    fn headless_process_without_private_discovery_never_becomes_ready(){
        let service=ManagedEmulator::new(config()).unwrap();let mut owned=fixture_owned(false);let root=fs::canonicalize(owned._discovery.path()).unwrap();
        let mut stage=Stage::Preflight;
        assert!(find_registration(&root,&service.config).unwrap().is_none());
        let failure=service.await_startup(&mut owned,&root,&mut stage,Duration::from_millis(5),Duration::from_millis(200)).unwrap_err();
        assert_eq!(stage,Stage::Discovery);
        assert!(failure.to_string().contains("did not publish an authenticated private discovery record"));
        assert_eq!(stage,Stage::Discovery);assert!(owned.session.is_none());owned.kill_owned().unwrap();assert!(owned.has_exited().unwrap());
    }

    #[test]
    fn failed_preflight_retains_only_typed_startup_diagnostic(){
        let temp=tempfile::tempdir().unwrap();let mut cfg=config();cfg.emulator_path=temp.path().join("PRIVATE_INVALID_PATH.exe");
        let service=ManagedEmulator::new(cfg).unwrap();
        let error=service.start().unwrap_err().to_string();let diag=service.startup_diagnostic().unwrap();
        assert_eq!(diag.code(),"emu_preflight");assert_eq!(diag.stage(),"preflight");assert_eq!(diag.exit_code(),None);assert!(!error.contains("PRIVATE_INVALID_PATH"));
    }

    #[test]
    fn avd_listing_uses_only_official_flag_and_validates_output() {
        let command = avd_list_command(Path::new("sdk-emulator"), None);
        assert_eq!(command.get_args().collect::<Vec<_>>(), [OsStr::new("-list-avds")]);
        assert_eq!(parse_avd_list(b"Pixel_8\r\nPixel-9.API35\n").unwrap(), ["Pixel_8", "Pixel-9.API35"]);
        assert!(parse_avd_list(b"").unwrap().is_empty());
        for bad in [b"-grpc\n".as_slice(), b"Pixel_8\nPixel_8\n", b"Pixel 8\n", b"Pixel_8\n\n", b"\xff", b"PRIVATE SDK ERROR: token=private\n"] {
            let error = parse_avd_list(bad).unwrap_err();
            assert!(!error.to_string().contains("private"));
        }
        assert!(parse_avd_list(&vec![b'a'; MAX_AVD_LIST + 1]).is_err());
        let many = (0..=MAX_AVD_COUNT).map(|i| format!("avd_{i}\n")).collect::<String>();
        assert!(parse_avd_list(many.as_bytes()).is_err());
    }

    #[test]
    fn bare_sdk_resolution_searches_only_absolute_path_entries() {
        let directory = tempfile::tempdir().unwrap();
        let directory = fs::canonicalize(directory.path()).unwrap();
        #[cfg(windows)]
        let file = directory.join("emulator.exe");
        #[cfg(not(windows))]
        let file = directory.join("emulator");
        fs::write(&file, b"fixture, not an executable program").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let search = std::env::join_paths([Path::new(""), Path::new("relative"), &directory]).unwrap();
        assert_eq!(resolve_executable_with_path(Path::new("emulator"), Some(&search)).unwrap(), fs::canonicalize(&file).unwrap());
        let unsafe_search = std::env::join_paths([Path::new(""), Path::new(".")]).unwrap();
        assert!(resolve_executable_with_path(Path::new("emulator"), Some(&unsafe_search)).is_err());
        assert!(resolve_executable_with_path(Path::new("emulator"), None).is_err());
        assert_eq!(resolve_executable_with_path(&file, None).unwrap(), fs::canonicalize(&file).unwrap());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
            assert!(resolve_executable_with_path(&file, None).is_err());
        }
    }

    #[test]
    fn explicit_avd_root_is_child_only_and_cannot_fallback() {
        let temp = tempfile::tempdir().unwrap();
        let root = resolve_avd_root(Some(temp.path())).unwrap().unwrap();
        let mut c = config(); c.avd_root = Some(root.clone());
        assert!(!avd_in_root(&root, &c.avd_name));
        let dir = root.join("Pixel_8.avd"); fs::create_dir(&dir).unwrap();
        fs::write(dir.join("config.ini"), "fixture=only\n").unwrap();
        fs::write(root.join("Pixel_8.ini"), format!("path={}\n",dir.display())).unwrap();
        assert!(avd_in_root(&root, &c.avd_name));
        let launch = emulator_command(&c, Path::new("emulator"), Path::new("private"), Some(&root));
        let listing = avd_list_command(Path::new("emulator"), Some(&root));
        for command in [launch, listing] {
            assert_eq!(command.get_envs().find(|(k,_)| *k == "ANDROID_AVD_HOME").and_then(|(_,v)| v), Some(root.as_os_str()));
        }
        fs::write(root.join("Pixel_8.ini"), format!("path={}\npath={}\n",dir.display(),dir.display())).unwrap();
        assert!(!avd_in_root(&root, &c.avd_name));
        fs::write(root.join("Pixel_8.ini"), format!("path={}\n",root.display())).unwrap();
        assert!(!avd_in_root(&root, &c.avd_name));
        assert!(resolve_avd_root(Some(Path::new("relative"))).is_err());
    }

    #[test]
    fn per_avd_resources_are_validated_official_flags_only() {
        let resources=EmulatorResources{memory_mb:4096,cpu_cores:2};
        assert!(ManagedEmulator::new_with_resources(config(),resources).is_ok());
        let c=config();let mut command=emulator_command(&c,Path::new("emulator"),Path::new("private"),None);
        append_resource_args(&mut command,resources).unwrap();
        let args:Vec<_>=command.get_args().map(|v|v.to_string_lossy().into_owned()).collect();
        assert_eq!(&args[args.len()-4..],["-memory","4096","-cores","2"]);
        assert!(!args.iter().any(|a|matches!(a.as_str(),"-wipe-data"|"-read-only"|"-grpc"|"-qemu")));
        for invalid in [EmulatorResources{memory_mb:2048,cpu_cores:2},EmulatorResources{memory_mb:3073,cpu_cores:2},EmulatorResources{memory_mb:8192,cpu_cores:5}] {
            assert!(ManagedEmulator::new_with_resources(config(),invalid).is_err());
        }
    }

    #[test]
    fn configuration_does_not_run_external_program() {
        let service = ManagedEmulator::new(config()).unwrap();
        assert_eq!(service.status().unwrap(), "stopped");
        assert!(!service.is_owned_running().unwrap());
        assert!(service.screenshot().is_err());
        assert!(service.stop().is_ok());
        let mut c = config(); c.avd_name = "-grpc".into();
        assert!(ManagedEmulator::new(c).is_err());
    }

    #[test]
    fn graphics_override_is_bounded_and_only_for_visible_single_guest() {
        let args = |service: &ManagedEmulator| {
            service.launch_command(Path::new("emulator"), Path::new("private"), None)
                .get_args().map(|arg| arg.to_string_lossy().into_owned()).collect::<Vec<_>>()
        };
        let mut visible = config();
        visible.headless = false;
        let baseline = args(&ManagedEmulator::new(visible.clone()).unwrap());
        assert_eq!(baseline, ["-avd","Pixel_8","-grpc-use-token","-grpc-use-jwt"]);
        assert_eq!(VisibleGraphics::default(), VisibleGraphics::Auto);
        for (graphics, expected) in [(VisibleGraphics::Auto,"auto"), (VisibleGraphics::Host,"host"), (VisibleGraphics::Software,"software")] {
            let service = ManagedEmulator::new(visible.clone()).unwrap().with_visible_graphics(graphics);
            let mut selected = baseline.clone();
            selected.extend(["-gpu".to_owned(), expected.to_owned()]);
            assert_eq!(args(&service), selected);
            let hidden = ManagedEmulator::new(config()).unwrap().with_visible_graphics(graphics);
            assert!(!args(&hidden).iter().any(|a| a == "-gpu"));
        }
    }

    #[test]
    fn command_never_binds_explicit_grpc_or_wipes_avd() {
        let c = config();
        let cmd = emulator_command(&c, Path::new("emulator"), Path::new("private"), None);
        let args: Vec<_> = cmd.get_args().map(|v| v.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["-avd","Pixel_8","-grpc-use-token","-grpc-use-jwt","-no-window"]);
        assert!(!args.iter().any(|v| v == "-grpc" || v == "-wipe-data"));
        assert!(sensitive_env_name(OsStr::new("LAP_AUTO_BOT_TOKEN")));
        assert!(sensitive_env_name(OsStr::new("telegram_secret")));
        assert!(sensitive_env_name(OsStr::new("ALLOWED_USER_IDS")));
        assert!(!sensitive_env_name(OsStr::new("ANDROID_HOME")));
        let mut c = c; c.headless = false;
        let cmd = emulator_command(&c, Path::new("emulator"), Path::new("private"), None);
        assert!(!cmd.get_args().any(|v| v == "-no-window"));
    }

    #[cfg(target_os="linux")]
    #[test]
    fn headless_uses_owned_xdg_discovery_without_changing_parent_or_visible() {
        let private = private_discovery().unwrap();
        let root = private.path();
        let parent = std::env::var_os("XDG_RUNTIME_DIR");
        let mut c = config();
        let mut cmd=emulator_command(&c,Path::new("emulator"),root,None);
        assert_eq!(cmd.get_envs().find(|(k,_)|*k=="XDG_RUNTIME_DIR").and_then(|(_,v)|v),Some(root.as_os_str()));
        // The strict launcher clears the child env; apply the private root
        // again afterwards so a copied host XDG value cannot change binding.
        strict_environment(&mut cmd,&std::env::current_exe().unwrap(),root,None).unwrap();
        private_discovery_env(&mut cmd,root,true);
        for k in ["ANDROID_EMULATOR_DISCOVERY_DIR","XDG_RUNTIME_DIR"] {
            assert_eq!(cmd.get_envs().find(|(name,_)|*name==k).and_then(|(_,v)|v),Some(root.as_os_str()));
        }
        c.headless=false;
        let visible=emulator_command(&c,Path::new("emulator"),root,None);
        assert!(!visible.get_envs().any(|(k,_)|k=="XDG_RUNTIME_DIR"));
        assert_eq!(std::env::var_os("XDG_RUNTIME_DIR"),parent);
    }

    #[test]
    fn discovery_requires_matching_avd_expected_port_and_both_auth_modes() {
        let root = private_discovery().unwrap();
        let r = registration(root.path());
        assert_eq!(parse_registration(&r, &config(), root.path()).unwrap().port, 8554);
        let mut c = config(); c.grpc_port = 8555;
        assert!(parse_registration(&r, &c, root.path()).is_err());
        assert!(parse_registration(&r.replace("Pixel_8", "other"), &config(),root.path()).is_err());
        assert!(parse_registration(&r.replace("grpc.jwks", "no_jwt"), &config(),root.path()).is_err());
        let e = parse_registration(&format!("{r}grpc.token=LEAKME\n"), &config(),root.path()).err().unwrap();
        assert!(!e.to_string().contains("LEAKME"));
        assert!(parse_registration(&r.replace("FAKE_ONLY_0123456789012345", "bad\r\nkey"), &config(),root.path()).is_err());
    }

    #[test]
    fn private_discovery_requires_a_single_record() {
        let root = private_discovery().unwrap();
        let root = fs::canonicalize(root.path()).unwrap();
        let running = root.join("avd").join("running"); fs::create_dir_all(&running).unwrap();
        assert!(find_registration(&root, &config()).unwrap().is_none());
        fs::write(running.join("pid_100.ini"), registration(&root)).unwrap();
        assert!(find_registration(&root, &config()).unwrap().is_some());
        fs::write(running.join("pid_101.ini"), registration(&root)).unwrap();
        assert!(find_registration(&root, &config()).is_err());
    }

    #[test]
    fn screenshot_bounds_and_orientation_fail_closed() {
        let (frame, can_touch) = frame_from_image(image(Some(0))).unwrap();
        assert!(verify_touch(&frame, can_touch, &[(479,853)]).is_ok());
        assert!(verify_touch(&frame, can_touch, &[(480,0)]).is_err());
        let (frame, can_touch) = frame_from_image(image(Some(1))).unwrap();
        assert!(verify_touch(&frame, can_touch, &[(1,1)]).is_err());
        let (frame, can_touch) = frame_from_image(image(None)).unwrap();
        assert!(verify_touch(&frame, can_touch, &[(1,1)]).is_err());
        let mut bad = image(Some(0)); bad.image = b"private screenshot error text".to_vec();
        assert!(!frame_from_image(bad).err().unwrap().to_string().contains("private"));
        assert!(png_dimensions(&png(u32::MAX,1)).is_err());
        assert_eq!(interpolate(100,0,1,2), 50);
    }
}

#[cfg(test)]
mod rpc_tests;

#[cfg(all(test,windows))]
#[test]
fn selected_windows_sdk_root_overrides_stale_environment_child_only(){
    let temp=tempfile::tempdir().unwrap();let sdk=temp.path().join("SDK with spaces");
    fs::create_dir_all(sdk.join("emulator")).unwrap();
    let exe=sdk.join("emulator/emulator.exe");fs::write(&exe,b"fixture only").unwrap();
    let exe=fs::canonicalize(exe).unwrap();
    let mut command=Command::new(&exe);command.env_clear().env("ANDROID_HOME","stale").env("ANDROID_SDK_ROOT","stale");
    assert!(pin_selected_windows_sdk(&mut command,&exe).is_err());
    fs::create_dir(sdk.join("platform-tools")).unwrap();
    fs::write(sdk.join("platform-tools/source.properties"),b"Pkg.Revision=37.0.1\n").unwrap();
    pin_selected_windows_sdk(&mut command,&exe).unwrap();
    for key in ["ANDROID_HOME","ANDROID_SDK_ROOT"]{
        let value=command.get_envs().find(|(k,_)|*k==key).and_then(|(_,v)|v).unwrap();
        assert_eq!(fs::canonicalize(value).unwrap(),fs::canonicalize(&sdk).unwrap());
    }
}

#[cfg(all(test,windows))]
mod private_windows_discovery_tests {
    use super::*;
    #[test]
    fn headless_aosp_gets_only_an_owned_per_launch_root_and_visible_keeps_profile() {
        let private=tempfile::tempdir().unwrap();
        let base=fs::canonicalize(private.path()).unwrap();
        let original=std::env::var_os("LOCALAPPDATA");
        let visible=windows_discovery_root(&base,false).unwrap();
        assert_eq!(visible,base);
        let mut visible_cmd=Command::new("unused");
        windows_child_discovery(&mut visible_cmd,&visible,false).unwrap();
        assert!(!visible_cmd.get_envs().any(|(k,_)|k.eq_ignore_ascii_case("LOCALAPPDATA")));
        let headless=windows_discovery_root(&base,true).unwrap();
        assert_eq!(headless,base.join("Temp"));
        let mut child=Command::new("unused");
        windows_child_discovery(&mut child,&headless,true).unwrap();
        assert!(child.get_envs().any(|(k,v)|k.eq_ignore_ascii_case("LOCALAPPDATA") && v==Some(base.as_os_str())));
        assert_eq!(std::env::var_os("LOCALAPPDATA"),original);
        assert!(windows_discovery_root(&base,true).is_err(),"must not reuse an existing Temp directory");
        assert!(windows_child_discovery(&mut child,&base,true).is_err());
    }
}
