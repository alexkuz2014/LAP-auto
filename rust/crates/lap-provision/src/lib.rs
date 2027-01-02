//! Windows-first provisioning of the official Android SDK. No bundled SDK,
//! Android image, Google login, ADB commands or license automation.
//!
//! The GUI must display Google's SDK terms and require an explicit acceptance
//! before setting `review_licenses`. Additional package license prompts are
//! handled exclusively by the user in the official SDK manager console.
use std::collections::BTreeSet;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, Write};
#[cfg(windows)]
use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub const SDK_TERMS_URL: &str = "https://developer.android.com/studio/#command-tools";
pub const JAVA_PREREQUISITE_URL: &str = "https://developer.android.com/studio";
pub const ACCELERATION_HELP_URL: &str = "https://developer.android.com/studio/run/emulator-acceleration";
pub const MANAGED_AVD: &str = "LAP_Auto";
pub const PLATFORM_TOOLS: &str = "platform-tools";
pub const PLAY_IMAGE: &str = "system-images;android-35;google_apis_playstore;x86_64";
// Published checksum on https://developer.android.com/studio/ for Windows.
// Intentionally pin the immutable build, not a mutable latest URL or checksum.
const TOOLS_URL: &str = "https://dl.google.com/android/repository/commandlinetools-win-15859902_latest.zip";
const TOOLS_SHA256: &str = "90ae805d20434428bffcb699c290860f19bb5f66a67e6b330067e3de801fb04a";
// Vendor-linked release: https://github.com/corretto/corretto-17/releases/tag/17.0.21.1.2
// SHA256 independently matches the official AWS release-checksum page.
const JAVA_URL: &str = "https://corretto.aws/downloads/resources/17.0.21.1.2/amazon-corretto-17.0.21.1.2-windows-x64-jdk.zip";
const JAVA_SHA256: &str = "2c8f079d861a42574718085186dccd0a15376dd6922f6abd395b4be436d780c2";
const JAVA_LOCAL_DIR: &str = "java17";
const MAX_DOWNLOAD: u64 = 256 * 1024 * 1024;
const MAX_EXTRACTED: u64 = 768 * 1024 * 1024;
const MAX_ENTRY: u64 = 256 * 1024 * 1024;
const MAX_ENTRIES: usize = 8192;
const MAX_METADATA: u64 = 64 * 1024;
const PIN_MARKER: &str = ".lap-pinned-sha256";

#[derive(Clone, Debug)]
pub struct ProvisionConfig {
    pub sdk_root: PathBuf,
    pub avd_root: PathBuf,
    pub java_home: Option<PathBuf>,
    /// User has reviewed and explicitly accepted SDK download terms, and
    /// chooses to review remaining package licenses in the official console.
    /// Never implies acceptance of future interactive package-license prompts.
    pub review_licenses: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProvisionedRuntime {
    pub emulator_path: PathBuf,
    pub avd_name: String,
    pub avd_root: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct ProvisionPlan {
    /// Existing eligible SDK and uniquely identified Play AVD, without edits.
    pub existing_runtime: Option<ProvisionedRuntime>,
    pub java_home: Option<PathBuf>,
    /// Structurally intact managed AVD needs an official SDK prerequisite.
    pub managed_platform_tools_missing: bool,
    /// A valid owned registration remains but its managed SDK/image needs repair.
    pub managed_runtime_needs_repair: bool,
    pub managed_sdk_root: PathBuf,
    pub managed_avd_root: PathBuf,
}

#[derive(Clone, Debug)]
pub struct ProvisionEvent {
    pub stage: &'static str,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProvisionError(&'static str);
impl fmt::Display for ProvisionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(self.0) }
}
impl std::error::Error for ProvisionError {}
fn err(message: &'static str) -> ProvisionError { ProvisionError(message) }
fn check_cancel(cancel: &AtomicBool) -> Result<(), ProvisionError> {
    if cancel.load(Ordering::Acquire) { Err(err("Provisioning cancelled. Existing AVD data was not wiped.")) } else { Ok(()) }
}
fn emit(progress: &impl Fn(ProvisionEvent), stage: &'static str, message: impl Into<String>) {
    progress(ProvisionEvent { stage, message: message.into() });
}

fn path_env(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from).filter(|path| path.is_absolute())
}
fn managed_base() -> Result<PathBuf, ProvisionError> {
    // This directory is per-user; never mutate system-wide SDK installations.
    let local = path_env("LOCALAPPDATA").filter(|path| path.is_dir())
        .ok_or_else(|| err("A Windows per-user LocalAppData directory is required for managed setup."))?;
    Ok(local.join("LAP-auto"))
}
impl ProvisionConfig {
    pub fn managed() -> Result<Self, ProvisionError> {
        let base = managed_base()?;
        Ok(Self { sdk_root: base.join("sdk"), avd_root: base.join("avd"), java_home: None, review_licenses: false })
    }
}

fn regular_metadata(path: &Path) -> Option<fs::Metadata> {
    let md = fs::symlink_metadata(path).ok()?;
    if md.file_type().is_symlink() { return None; }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if md.file_attributes() & 0x400 != 0 { return None; } // reparse points, incl. junctions
    }
    Some(md)
}
fn real_file(path: &Path) -> bool { regular_metadata(path).is_some_and(|md| md.is_file()) }
fn real_dir(path: &Path) -> bool { regular_metadata(path).is_some_and(|md| md.is_dir()) }
fn read_small(path: &Path) -> Option<String> {
    let md = regular_metadata(path)?;
    if !md.is_file() || md.len() > MAX_METADATA { return None; }
    let file = File::open(path).ok()?;
    let mut text = String::new();
    file.take(MAX_METADATA + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 <= MAX_METADATA).then_some(text)
}
fn setting<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let mut matches = text.lines().filter_map(|line| line.split_once('='))
        .filter(|(k,_)| k.trim() == key).map(|(_,v)| v.trim());
    let value = matches.next()?;
    matches.next().is_none().then_some(value)
}
fn java_major(release: &str) -> Option<u32> {
    let version = setting(release, "JAVA_VERSION")?.trim_matches('"');
    let first = version.split(['.','-','+']).next()?.parse().ok()?;
    if first == 1 { return version.split('.').nth(1)?.parse().ok(); }
    Some(first)
}
fn exe_name(name: &str) -> String { if cfg!(windows) { format!("{name}.exe") } else { name.into() } }
fn java_at(home: &Path) -> Option<PathBuf> {
    if !home.is_absolute() || !home.is_dir() { return None; }
    // Read release metadata; detect() never runs an external program.
    let meta = read_small(&home.join("release"))?;
    if java_major(&meta)? < 17 || !real_file(&home.join("bin").join(exe_name("java"))) { return None; }
    Some(home.to_path_buf())
}
fn java_candidates(config: &ProvisionConfig) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(home) = config.java_home.clone() { candidates.push(home); }
    if let Some(parent) = config.sdk_root.parent() {
        let local = parent.join(JAVA_LOCAL_DIR);
        if read_small(&local.join(PIN_MARKER)).as_deref().map(str::trim) == Some(JAVA_SHA256) { candidates.push(local); }
    }
    for key in ["STUDIO_JDK", "JAVA_HOME", "JDK_HOME"] {
        if let Some(home) = path_env(key) { candidates.push(home); }
    }
    for key in ["ProgramFiles", "ProgramW6432", "LOCALAPPDATA"] {
        if let Some(root) = path_env(key) {
            candidates.push(root.join("Android").join("Android Studio").join("jbr"));
            candidates.push(root.join("Programs").join("Android Studio").join("jbr"));
            for vendor in ["Eclipse Adoptium", "Amazon Corretto", "Microsoft", "Java"] {
                if let Ok(entries) = fs::read_dir(root.join(vendor)) {
                    candidates.extend(entries.take(64).flatten().map(|entry| entry.path()));
                }
            }
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path).filter(|dir| dir.is_absolute()).take(256) {
            if let Some(home) = dir.parent().filter(|_| dir.file_name().is_some_and(|v| v.eq_ignore_ascii_case("bin"))) {
                candidates.push(home.to_path_buf());
            }
        }
    }
    candidates
}
fn valid_avd(name: &str) -> bool {
    !name.is_empty() && name.len() <= 128 && name.as_bytes()[0].is_ascii_alphanumeric()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}
fn emulator_at(sdk: &Path) -> Option<PathBuf> {
    let path = sdk.join("emulator").join(exe_name("emulator"));
    (sdk.is_absolute() && real_file(&path)).then_some(path)
}
// AOSP ConfigDirs::isValidSdkRoot needs the platform-tools directory even
// when the application never invokes adb. Refuse an empty placeholder.
fn platform_tools_present(sdk:&Path)->bool {
    let package=sdk.join(PLATFORM_TOOLS);
    real_dir(&package) && read_small(&package.join("source.properties"))
        .as_deref().and_then(|text|setting(text,"Pkg.Revision")).is_some_and(|revision|!revision.is_empty())
}
/// Read-only prerequisite check; no guest, ADB, path echo or mutation.
pub fn check_runtime_sdk_dependency(runtime:&ProvisionedRuntime)->Result<(),ProvisionError>{
    let Some(package)=runtime.emulator_path.parent().filter(|p|p.file_name().is_some_and(|n|n.eq_ignore_ascii_case("emulator"))) else {
        return Err(err("Выберите официальный SDK/emulator/emulator.exe."));
    };
    let Some(sdk)=package.parent().filter(|p|p.is_absolute()) else {return Err(err("Нужен абсолютный путь к SDK."));};
    if !platform_tools_present(sdk){return Err(err("В выбранном SDK отсутствует или повреждён обязательный Android SDK Platform-Tools. Для управляемой среды запустите подготовку SDK; данные AVD сохраняются. LAP-auto не выполняет команды ADB."));}
    Ok(())
}
fn image_relative(properties: &str) -> Option<PathBuf> {
    let relative = setting(properties, "image.sysdir.1")?.replace('\\', "/");
    let relative = relative.trim_end_matches('/');
    let parts: Vec<_> = relative.split('/').collect();
    if parts.len() != 4 || parts[0] != "system-images" || !parts[1].starts_with("android-")
        || !parts[1].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || parts[2] != "google_apis_playstore" || parts[3] != "x86_64" { return None; }
    Some(PathBuf::from(relative))
}
fn registered_image(avd_root: &Path, name: &str) -> Option<PathBuf> {
    if !valid_avd(name) || !avd_root.is_absolute() || !real_dir(avd_root) { return None; }
    let reg = read_small(&avd_root.join(format!("{name}.ini")))?;
    let dir = avd_root.join(format!("{name}.avd"));
    if !real_dir(&dir) { return None; }
    // Do not follow a registration pointing to another user's unrelated AVD.
    let registered = PathBuf::from(setting(&reg, "path")?);
    if !registered.is_absolute() || fs::canonicalize(&registered).ok()? != fs::canonicalize(&dir).ok()? { return None; }
    let properties = read_small(&dir.join("config.ini"))?;
    image_relative(&properties)
}
fn runtime_at(sdk: &Path, avd_root: &Path, name: &str) -> Option<ProvisionedRuntime> {
    let executable = emulator_at(sdk)?;
    let relative = registered_image(avd_root, name)?;
    if !real_file(&sdk.join(relative).join("system.img")) { return None; }
    Some(ProvisionedRuntime { emulator_path: executable, avd_name: name.into(), avd_root: Some(avd_root.to_path_buf()) })
}
fn default_avd_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(root) = path_env("ANDROID_AVD_HOME") { roots.push(root); }
    for key in ["ANDROID_EMULATOR_HOME", "ANDROID_USER_HOME"] {
        if let Some(root) = path_env(key) { roots.push(root.join("avd")); }
    }
    if let Some(root) = path_env("USERPROFILE").or_else(|| path_env("HOME")) { roots.push(root.join(".android").join("avd")); }
    roots
}
fn external_sdk_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for key in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] { if let Some(root) = path_env(key) { roots.push(root); } }
    if let Some(root) = path_env("LOCALAPPDATA") { roots.push(root.join("Android").join("Sdk")); }
    roots
}
fn unique_external_runtime(config: &ProvisionConfig) -> Option<ProvisionedRuntime> {
    let mut found = Vec::new();
    for sdk in external_sdk_roots() {
        if emulator_at(&sdk).is_none() || !platform_tools_present(&sdk) { continue; }
        for root in default_avd_roots() {
            if root == config.avd_root { continue; }
            let Ok(entries) = fs::read_dir(&root) else { continue };
            for entry in entries.take(512).flatten() {
                let path = entry.path();
                if path.extension().and_then(|v| v.to_str()) != Some("ini") { continue; }
                let Some(name) = path.file_stem().and_then(|v| v.to_str()) else { continue };
                if let Some(runtime) = runtime_at(&sdk, &root, name) {
                    if !found.contains(&runtime) { found.push(runtime); }
                    if found.len() > 1 { return None; } // never arbitrarily choose someone else's AVD
                }
            }
        }
    }
    found.pop()
}

// A partial registration is a claim on an owned account. Only a definite
// absence permits automatic discovery of an external AVD.
fn managed_profile_present(root: &Path) -> Result<bool, ProvisionError> {
    let inaccessible = || err("Не удалось проверить папку профиля LAP_Auto. Проверьте доступ и повторите проверку. Другой профиль не выбран.");
    match fs::symlink_metadata(root) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Ok(_) if real_dir(root) => (),
        _ => return Err(inaccessible()),
    }
    for extension in ["ini", "avd"] {
        match fs::symlink_metadata(root.join(format!("{MANAGED_AVD}.{extension}"))) {
            Ok(_) => return Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => return Err(inaccessible()),
        }
    }
    Ok(false)
}

/// Read-only discovery: no downloads, processes, license changes, or guest data.
pub fn detect(config: &ProvisionConfig) -> Result<ProvisionPlan, ProvisionError> {
    if !config.sdk_root.is_absolute() || !config.avd_root.is_absolute() || config.sdk_root == config.avd_root {
        return Err(err("Separate absolute SDK and AVD directories are required."));
    }
    let owned = managed_profile_present(&config.avd_root)?;
    let mut managed_platform_tools_missing = false;
    let mut managed_runtime_needs_repair = false;
    let existing_runtime = if owned {
        // An existing profile is an account boundary, even when a package or
        // part of its registration went missing. Never fall back to another
        // SDK's otherwise valid AVD during automatic recovery.
        let relative = registered_image(&config.avd_root, MANAGED_AVD).ok_or_else(||
            err("Профиль LAP_Auto зарегистрирован не полностью или несовместим. Его данные не изменены; другой профиль не выбран. Восстановите регистрацию из своей резервной копии и повторите проверку."))?;
        let missing_image = !real_file(&config.sdk_root.join(&relative).join("system.img"));
        if missing_image && relative != Path::new(multi::IMAGE_RELATIVE) {
            return Err(err("У существующего LAP_Auto отсутствует образ другой версии Android. Восстановите именно его через SDK Manager и повторите проверку. Профиль не изменён."));
        }
        let managed = runtime_at(&config.sdk_root, &config.avd_root, MANAGED_AVD);
        managed_runtime_needs_repair = managed.is_none();
        managed_platform_tools_missing = managed.is_some() && !platform_tools_present(&config.sdk_root);
        if managed_platform_tools_missing { None } else { managed }
    } else {
        unique_external_runtime(config)
    };
    let java_home = java_candidates(config).iter().find_map(|candidate| java_at(candidate));
    Ok(ProvisionPlan { existing_runtime, java_home, managed_platform_tools_missing, managed_runtime_needs_repair, managed_sdk_root: config.sdk_root.clone(), managed_avd_root: config.avd_root.clone() })
}

#[cfg(test)]
fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}
fn checksum_matches(actual: &str, expected: &str) -> bool {
    expected.len() == 64 && expected.bytes().all(|b| b.is_ascii_hexdigit()) && actual.eq_ignore_ascii_case(expected)
}
#[derive(Clone, Copy)]
enum ArchiveKind { Tools, Java }
impl ArchiveKind {
    fn allows_root(self, root: &str) -> bool {
        match self { Self::Tools => root == "cmdline-tools", Self::Java => root.starts_with("jdk17") || root.starts_with("amazon-corretto-17") }
    }
    fn rootless_java_component(self, component: &str) -> bool {
        // Amazon's own Windows packaging build.gradle begins with a rootless
        // JDK image; released archives can wrap it in a JDK-named directory.
        // Accept either shape, never mixed or arbitrary root-level content.
        matches!(self, Self::Java) && matches!(component,
            "bin" | "conf" | "include" | "jmods" | "legal" | "lib" | "man" | "release"
            | "ADDITIONAL_LICENSE_INFO" | "ASSEMBLY_EXCEPTION" | "LICENSE" | "README" | "README.md" | "commitId.txt" | "version.txt")
    }
    fn url(self) -> &'static str { match self { Self::Tools => TOOLS_URL, Self::Java => JAVA_URL } }
    fn checksum(self) -> &'static str { match self { Self::Tools => TOOLS_SHA256, Self::Java => JAVA_SHA256 } }
    fn label(self) -> &'static str { match self { Self::Tools => "Google Android command-line tools", Self::Java => "Amazon Corretto 17 OpenJDK" } }
}
#[cfg(test)]
fn safe_zip_name(name: &str) -> Result<PathBuf, ProvisionError> { safe_zip_name_for(name, ArchiveKind::Tools) }
fn safe_zip_name_for(name: &str, kind: ArchiveKind) -> Result<PathBuf, ProvisionError> {
    // Explicit Windows-safe normalization, including ADS and DOS device names.
    // Never call ZipFile::mangled_name which would silently rewrite traversal.
    let name = name.strip_suffix('/').unwrap_or(name);
    let mut path = PathBuf::new();
    let mut parts = name.split('/').peekable();
    let first = *parts.peek().ok_or_else(|| err("Invalid official archive layout."))?;
    if !kind.allows_root(first) {
        if !kind.rootless_java_component(first) { return Err(err("Invalid official archive layout.")); }
        // Synthetic staging root distinct from any allowed original root.
        path.push("corretto-rootless");
    }
    for part in parts {
        let reserved = part.split('.').next().unwrap_or("").to_ascii_uppercase();
        let device = matches!(reserved.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (reserved.len() == 4 && (reserved.starts_with("COM") || reserved.starts_with("LPT")) && matches!(reserved.as_bytes()[3],b'1'..=b'9'));
        if part.is_empty() || part.len() > 220 || part == "." || part == ".." || part.ends_with('.') || device
            || !part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'_'|b'-'|b'.'|b'+'|b'@')) {
            return Err(err("Unsafe path in SDK archive."));
        }
        path.push(part);
    }
    Ok(path)
}

#[cfg(test)]
fn extract_verified_archive(reader: impl Read + Seek, destination: &Path, cancel: &AtomicBool) -> Result<(), ProvisionError> {
    extract_archive_kind(reader, destination, cancel, ArchiveKind::Tools).map(|_| ())
}
fn extract_archive_kind(reader: impl Read + Seek, destination: &Path, cancel: &AtomicBool, kind: ArchiveKind) -> Result<PathBuf, ProvisionError> {
    let mut archive = zip::ZipArchive::new(reader).map_err(|_| err("Invalid SDK ZIP archive."))?;
    if archive.len() == 0 || archive.len() > MAX_ENTRIES { return Err(err("SDK ZIP contains too many or no entries.")); }
    let mut names = BTreeSet::new();
    let mut total = 0u64;
    let mut archive_root = None;
    for index in 0..archive.len() {
        check_cancel(cancel)?;
        let mut entry = archive.by_index(index).map_err(|_| err("Invalid SDK ZIP entry."))?;
        let relative = safe_zip_name_for(entry.name(), kind)?;
        let root = relative.components().next().ok_or_else(|| err("Archive has no root."))?.as_os_str().to_owned();
        if archive_root.as_ref().is_some_and(|previous| previous != &root) { return Err(err("Official archive has more than one root.")); }
        archive_root = Some(root);
        if entry.enclosed_name().is_none() || !names.insert(relative.to_string_lossy().to_ascii_lowercase()) {
            return Err(err("Unsafe or duplicate SDK ZIP entry."));
        }
        let file_kind = entry.unix_mode().unwrap_or(0) & 0o170000;
        if entry.is_dir() {
            if !matches!(file_kind,0|0o040000) { return Err(err("SDK ZIP contains non-directory metadata.")); }
            fs::create_dir_all(destination.join(relative)).map_err(|_| err("Could not create SDK extraction directory."))?;
        } else {
            if !matches!(file_kind,0|0o100000) || relative.components().count() == 1 { return Err(err("SDK ZIP contains a link or unsupported file type.")); }
            let expected = entry.size();
            if expected > MAX_ENTRY || total.saturating_add(expected) > MAX_EXTRACTED { return Err(err("SDK ZIP extraction limit exceeded.")); }
            let target = destination.join(relative);
            let parent = target.parent().ok_or_else(|| err("Invalid SDK ZIP path."))?;
            fs::create_dir_all(parent).map_err(|_| err("Could not create SDK extraction directory."))?;
            let mut out = OpenOptions::new().write(true).create_new(true).open(target).map_err(|_| err("Could not safely create SDK archive file."))?;
            let mut written = 0u64;
            let mut buf = [0u8; 64 * 1024];
            loop {
                check_cancel(cancel)?;
                let n = entry.read(&mut buf).map_err(|_| err("SDK ZIP decompression failed."))?;
                if n == 0 { break; }
                written += n as u64;
                if written > expected || total.saturating_add(written) > MAX_EXTRACTED { return Err(err("SDK ZIP extraction limit exceeded.")); }
                out.write_all(&buf[..n]).map_err(|_| err("Could not write SDK archive file."))?;
            }
            if written != expected { return Err(err("SDK ZIP entry size did not match metadata.")); }
            total += written;
        }
    }
    archive_root.map(|root| destination.join(root)).ok_or_else(|| err("Official archive had no root directory."))
}

mod keyboard;
pub use keyboard::{ManagedKeyboardState, managed_keyboard_state, enable_managed_keyboard};
mod disk;
pub use disk::{probe_managed_disk,ManagedDiskSpace};
mod multi;
pub use multi::{estimate_managed_avds, list_managed_avds, plan_managed_avds, provision_managed_avds, provision_managed_avds_with_disk_fallback,
    ManagedAvdAction, ManagedAvdInstance, ManagedAvdPlan, ManagedAvdPlanEntry,
    ManagedAvdRegistration, ManagedAvdResourceEstimate, ManagedAvdSpec,
    MAX_MANAGED_AVDS, MIN_MANAGED_RAM_MB, MAX_MANAGED_RAM_MB, MAX_MANAGED_CPU_CORES};

#[cfg(any(windows, test))]
mod acceleration;

/// Explicit worker-side diagnostic for a selected Windows SDK. No PATH lookup,
/// SDK installation, AVD boot, or account/device access. Filesystem discovery
/// (`detect`) deliberately never calls this or executes any external program.
pub fn check_runtime_acceleration(runtime: &ProvisionedRuntime, cancel: &AtomicBool) -> Result<(), ProvisionError> {
    check_cancel(cancel)?;
    #[cfg(windows)]
    { windows::check_accel(runtime, cancel) }
    #[cfg(not(windows))]
    { let _ = runtime; Err(err("Проверка аппаратного ускорения доступна только в Windows.")) }
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
mod windows_console;

/// Blocking worker operation. The caller must not run this on the UI thread.
/// No emulator launch, credentials, or terms acceptance are automated.
pub fn provision(config: &ProvisionConfig, cancel: &AtomicBool, progress: impl Fn(ProvisionEvent)) -> Result<ProvisionedRuntime, ProvisionError> {
    check_cancel(cancel)?;
    emit(&progress,"detect","Checking installed Android SDK, AVD and Java.");
    let plan = detect(config)?;
    #[cfg(windows)]
    { windows::provision_windows(config, plan, cancel, &progress) }
    #[cfg(not(windows))]
    {
        // Read-only existing-runtime discovery is portable, managed SDK
        // bootstrap is deliberately Windows x64 only in this version.
        if let Some(runtime) = plan.existing_runtime { return Ok(runtime); }
        Err(err("Managed Android SDK provisioning is supported on Windows x64 only."))
    }
}

#[cfg(test)]
mod tests;

// Shipping CLI regression: a synthetic old SDK and existing profile, never
// an installed user SDK or real AVD. Only fixture metadata is written.
pub fn sdk_repair_smoke()->bool {
    let result=(||->Option<()>{
        let dir=tempfile::tempdir().ok()?;let root=fs::canonicalize(dir.path()).ok()?;
        let sdk=root.join("sdk");let avd=root.join("avd");
        let mut c=ProvisionConfig{sdk_root:sdk.clone(),avd_root:avd.clone(),java_home:None,review_licenses:false};
        let put=|p:&Path,data:&[u8]|->Option<()>{fs::create_dir_all(p.parent()?).ok()?;fs::write(p,data).ok()?;Some(())};
        let tools=sdk.join("cmdline-tools/latest");
        for file in ["bin/sdkmanager.bat","bin/avdmanager.bat","lib/sdkmanager-classpath.jar","lib/avdmanager-classpath.jar","source.properties"] {put(&tools.join(file),b"fixture")?;}
        put(&tools.join(PIN_MARKER),TOOLS_SHA256.as_bytes())?;
        let emulator=sdk.join("emulator");
        put(&emulator.join(exe_name("emulator")),b"fixture")?;
        put(&emulator.join(exe_name("emulator-check")),b"fixture")?;
        put(&emulator.join("package.xml"),b"<repository><localPackage path='emulator'/></repository>")?;
        let image=sdk.join("system-images/android-35/google_apis_playstore/x86_64");
        put(&image.join("system.img"),b"preserve-image")?;
        put(&image.join("source.properties"),b"SystemImage.TagId=google_apis_playstore\nSystemImage.Abi=x86_64\nAndroidVersion.ApiLevel=35\n")?;
        put(&image.join("package.xml"),format!("<repository><localPackage path='{PLAY_IMAGE}'/></repository>").as_bytes())?;
        let owned=avd.join("LAP_Auto.avd");
        put(&avd.join("LAP_Auto.ini"),format!("path={}\n",owned.display()).as_bytes())?;
        put(&owned.join("config.ini"),b"image.sysdir.1=system-images/android-35/google_apis_playstore/x86_64/\n")?;
        put(&owned.join("userdata-qemu.img"),b"preserve-owned-data")?;
        let before=detect(&c).ok()?;
        if !before.managed_platform_tools_missing||before.existing_runtime.is_some()||multi::required_managed_packages(&c)!=[PLATFORM_TOOLS]{return None;}
        if multi::prepare_managed_packages(&c,||panic!("license gate missing")).is_ok(){return None;}
        c.review_licenses=true;
        multi::prepare_managed_packages(&c,||{
            put(&sdk.join("platform-tools/source.properties"),b"Pkg.Revision=37.0.1\n").ok_or_else(||err("fixture write failed"))?;
            put(&sdk.join("platform-tools/package.xml"),b"<repository><localPackage path='platform-tools'/></repository>").ok_or_else(||err("fixture write failed"))?;
            Ok(())
        }).ok()?;
        let after=detect(&c).ok()?;
        if after.managed_platform_tools_missing||after.existing_runtime.is_none()||!multi::required_managed_packages(&c).is_empty()||fs::read(image.join("system.img")).ok()?!=b"preserve-image"||fs::read(owned.join("userdata-qemu.img")).ok()?!=b"preserve-owned-data"{return None;}
        // Exercise the new recovery contract in the shipped executable, too.
        // Rename only files created above in this disposable fixture.
        let system = image.join("system.img");
        let saved = image.join("fixture-saved.img");
        fs::rename(&system, &saved).ok()?;
        let missing_image = detect(&c).ok()?;
        if !missing_image.managed_runtime_needs_repair || missing_image.existing_runtime.is_some() { return None; }
        fs::rename(&saved, &system).ok()?;
        let restored = detect(&c).ok()?.existing_runtime?;
        if restored.avd_name != MANAGED_AVD || restored.avd_root.as_ref() != Some(&avd) { return None; }
        let registration = avd.join("LAP_Auto.ini");
        fs::rename(&registration, avd.join("fixture-saved.ini")).ok()?;
        if detect(&c).is_ok() || fs::read(owned.join("userdata-qemu.img")).ok()? != b"preserve-owned-data" { return None; }
        Some(())
    })();
    result.is_some()
}
