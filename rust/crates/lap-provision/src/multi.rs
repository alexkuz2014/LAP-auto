//! Explicit, independent app-owned AVD selection. No existing userdata,
//! credentials, account state or snapshots are copied, reset, or synchronized.
use super::*;
use quick_xml::{events::Event, Reader};

pub const MAX_MANAGED_AVDS: usize = 5;
pub const MIN_MANAGED_RAM_MB: u32 = 3072;
pub const MAX_MANAGED_RAM_MB: u32 = 8192;
pub const MAX_MANAGED_CPU_CORES: u8 = 4;
const MAX_AVD_DIRECTORY_ENTRIES: usize = 512;
pub(super) const IMAGE_RELATIVE: &str = "system-images/android-35/google_apis_playstore/x86_64";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManagedAvdSpec {
    pub name: String,
    /// Guest RAM requested at launch (MiB), not a host memory reservation.
    pub memory_mb: u32,
    /// Virtual CPU cores requested at launch, not a measured host quota.
    pub cpu_cores: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ManagedAvdResourceEstimate {
    pub instances: usize,
    pub guest_ram_mb: u32,
    pub recommended_host_ram_mb: u32,
    pub guest_cpu_cores: u32,
    pub recommended_host_logical_cores: u32,
    pub estimated_free_disk_gib: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManagedAvdRegistration {
    pub runtime: ProvisionedRuntime,
    /// Exact canonical writable profile directory, distinct for every account.
    pub writable_avd_dir: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManagedAvdInstance {
    pub runtime: ProvisionedRuntime,
    pub writable_avd_dir: PathBuf,
    pub memory_mb: u32,
    pub cpu_cores: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManagedAvdAction {
    ReuseExisting(ManagedAvdRegistration),
    CreateFresh,
    /// Existing/incomplete registration, incompatible image or unsafe path.
    /// Never change it automatically, even if a user selected this name.
    BlockedConflict,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManagedAvdPlanEntry {
    pub spec: ManagedAvdSpec,
    pub action: ManagedAvdAction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManagedAvdPlan {
    pub entries: Vec<ManagedAvdPlanEntry>,
    /// Verified pinned CLI marker and expected installed-package metadata.
    /// Not a claim that every mutable installed SDK file is re-hashed.
    pub sdk_ready: bool,
    pub requires_license_review: bool,
    pub needs_java_bootstrap: bool,
    pub estimate: ManagedAvdResourceEstimate,
}

fn managed_name(name: &str) -> bool {
    let uppercase = name.to_ascii_uppercase();
    let dos_device = matches!(uppercase.as_str(), "CON"|"PRN"|"AUX"|"NUL")
        || (uppercase.len()==4 && (uppercase.starts_with("COM") || uppercase.starts_with("LPT")) && matches!(uppercase.as_bytes()[3],b'0'..=b'9'));
    !dos_device && !name.is_empty() && name.len()<=64 && name.as_bytes()[0].is_ascii_alphanumeric()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'_'|b'-'))
}

impl ManagedAvdSpec {
    pub fn validate(&self) -> Result<(), ProvisionError> {
        if !managed_name(&self.name) { return Err(err("Use a distinct AVD name of 1–64 ASCII letters, numbers, underscores or hyphens, beginning with a letter or number.")); }
        // AOSP current Android Emulator enforces up to 3 GiB minimum on
        // API34+/large profiles. Restrict resource requests to an app policy
        // of 3–8 GiB and 1–4 virtual cores, never an arbitrary flag/string.
        if !(MIN_MANAGED_RAM_MB..=MAX_MANAGED_RAM_MB).contains(&self.memory_mb) || self.memory_mb % 256 != 0 {
            return Err(err("Each AVD must request 3072–8192 MiB RAM in 256 MiB increments."));
        }
        if !(1..=MAX_MANAGED_CPU_CORES).contains(&self.cpu_cores) { return Err(err("Each AVD must request 1–4 virtual CPU cores.")); }
        Ok(())
    }
}

/// Conservative planning estimate, not benchmarks or a guarantee of game
/// compatibility or performance. Includes 1 GiB/guest overhead, 4 GiB host
/// headroom, 2 host logical cores, 12 GiB/guest writable space, 10 GiB shared
/// SDK/image/headroom. Real downloads, guest data and snapshots can grow more.
pub fn estimate_managed_avds(specs: &[ManagedAvdSpec]) -> Result<ManagedAvdResourceEstimate, ProvisionError> {
    if !(1..=MAX_MANAGED_AVDS).contains(&specs.len()) { return Err(err("Select between one and five owned AVDs.")); }
    let mut seen=BTreeSet::new();
    let mut ram=0u32;
    let mut cores=0u32;
    for spec in specs {
        spec.validate()?;
        if !seen.insert(spec.name.to_ascii_lowercase()) { return Err(err("Each selected AVD needs a distinct name (case-insensitive).")); }
        ram+=spec.memory_mb;
        cores+=u32::from(spec.cpu_cores);
    }
    let n=specs.len() as u32;
    Ok(ManagedAvdResourceEstimate{instances:specs.len(),guest_ram_mb:ram,recommended_host_ram_mb:ram+1024*n+4096,
        guest_cpu_cores:cores,recommended_host_logical_cores:cores+2,estimated_free_disk_gib:12*n+10})
}

pub(super) fn roots_structurally_managed(config:&ProvisionConfig)->Result<(),ProvisionError>{
    if !config.sdk_root.is_absolute() || !config.avd_root.is_absolute()
        || config.sdk_root.file_name().and_then(|v|v.to_str())!=Some("sdk")
        || config.avd_root.file_name().and_then(|v|v.to_str())!=Some("avd")
        || config.sdk_root.parent()!=config.avd_root.parent() {
        return Err(err("Managed AVDs must use the dedicated sibling SDK and AVD directories."));
    }
    for path in [config.sdk_root.parent().unwrap(),config.sdk_root.as_path(),config.avd_root.as_path()] {
        if fs::symlink_metadata(path).is_ok() && !real_dir(path) { return Err(err("Unsafe managed SDK or AVD directory.")); }
    }
    Ok(())
}

pub(super) fn package_metadata_matches(path:&Path,expected:&str)->bool {
    let Some(text)=read_small(path) else{return false};
    let mut reader=Reader::from_str(&text);
    let mut found=false;
    let mut depth=0usize;
    let mut roots=0usize;
    loop {
        match reader.read_event() {
            Ok(Event::Start(element))=>{
                if depth==0 {roots+=1;}
                depth+=1;
                if depth>64 || roots>1{return false}
                if element.local_name().as_ref()==b"localPackage" {
                    if found || !local_package_element_matches(&element,expected){return false}
                    found=true;
                }
            }
            Ok(Event::Empty(element))=>{
                if depth==0 {roots+=1;}
                if roots>1{return false}
                if element.local_name().as_ref()==b"localPackage" {
                    if found || !local_package_element_matches(&element,expected){return false}
                    found=true;
                }
            }
            Ok(Event::End(_))=>{if depth==0{return false} depth-=1;}
            // No DTD/external entity processing of metadata files.
            Ok(Event::DocType(_)) | Err(_)=>return false,
            Ok(Event::Eof)=>return found && depth==0 && roots==1,
            _=>(),
        }
    }
}
fn local_package_element_matches(element:&quick_xml::events::BytesStart<'_>,expected:&str)->bool {
    let mut attribute_path=None;
    for attribute in element.attributes(){
        let Ok(attribute)=attribute else{return false};
        if attribute.key.as_ref()==b"path" {
            if attribute_path.is_some(){ return false; }
            attribute_path=Some(attribute.value.as_ref()==expected.as_bytes());
        }
    }
    attribute_path==Some(true)
}

fn managed_image_dir(config:&ProvisionConfig)->PathBuf { config.sdk_root.join(IMAGE_RELATIVE) }
fn real_chain(base:&Path,relative:&str)->bool {
    let mut path=base.to_path_buf();
    if !real_dir(&path){return false}
    for part in relative.split('/') { path.push(part); if !real_dir(&path){return false} }
    true
}

pub(super) fn verified_managed_android_packages(config:&ProvisionConfig)->bool {
    if roots_structurally_managed(config).is_err(){return false}
    let tools=config.sdk_root.join("cmdline-tools/latest");
    if !real_chain(&config.sdk_root,"cmdline-tools/latest/lib") || !real_chain(&config.sdk_root,"cmdline-tools/latest/bin")
        || read_small(&tools.join(PIN_MARKER)).as_deref().map(str::trim)!=Some(TOOLS_SHA256)
        || !real_file(&tools.join("lib/avdmanager-classpath.jar")) || !real_file(&tools.join("lib/sdkmanager-classpath.jar"))
        || !real_file(&tools.join("bin/avdmanager.bat")) || !real_file(&tools.join("bin/sdkmanager.bat"))
        || !real_file(&tools.join("source.properties")) {return false}
    if !real_chain(&config.sdk_root,"emulator") || emulator_at(&config.sdk_root).is_none()
        || !real_file(&config.sdk_root.join("emulator").join(exe_name("emulator-check")))
        || !package_metadata_matches(&config.sdk_root.join("emulator/package.xml"),"emulator") {return false}
    if !real_chain(&config.sdk_root,IMAGE_RELATIVE){return false}
    let image=managed_image_dir(config);
    let Some(properties)=read_small(&image.join("source.properties")) else{return false};
    real_file(&image.join("system.img")) && package_metadata_matches(&image.join("package.xml"),PLAY_IMAGE)
        && setting(&properties,"SystemImage.TagId")==Some("google_apis_playstore")
        && setting(&properties,"SystemImage.Abi")==Some("x86_64")
        && setting(&properties,"AndroidVersion.ApiLevel")==Some("35")
}

pub(super) fn verified_managed_sdk(config:&ProvisionConfig)->bool {
    verified_managed_android_packages(config) && real_chain(&config.sdk_root,PLATFORM_TOOLS)
        && platform_tools_present(&config.sdk_root)
        && package_metadata_matches(&config.sdk_root.join("platform-tools/package.xml"),PLATFORM_TOOLS)
}
pub(super) fn required_managed_packages(config:&ProvisionConfig)->Vec<&'static str>{
    if verified_managed_sdk(config){vec![]}
    else if verified_managed_android_packages(config){vec![PLATFORM_TOOLS]}
    else {vec!["emulator",PLAY_IMAGE,PLATFORM_TOOLS]}
}
// The SDK may already be complete after the acceleration or AVD step failed.
// Never run sdkmanager (including license review) for an already verified SDK.
pub(super) fn prepare_managed_packages(
    config: &ProvisionConfig, install: impl FnOnce() -> Result<(), ProvisionError>,
) -> Result<bool, ProvisionError> {
    if verified_managed_sdk(config) { return Ok(false); }
    if !config.review_licenses { return Err(err("Managed SDK setup requires explicit review of SDK terms and package licenses.")); }
    install()?;
    if !verified_managed_sdk(config) { return Err(err("SDK Manager finished, but the emulator, Platform-Tools package or Google Play image did not verify. Check the managed SDK and retry; no AVD was created.")); }
    Ok(true)
}

fn exact_managed_registration(config:&ProvisionConfig,name:&str)->Option<ManagedAvdRegistration>{
    if !managed_name(name){return None}
    let runtime=runtime_at(&config.sdk_root,&config.avd_root,name)?;
    let directory=config.avd_root.join(format!("{name}.avd"));
    let registration=read_small(&config.avd_root.join(format!("{name}.ini")))?;
    let registered=PathBuf::from(setting(&registration,"path")?);
    if !registered.is_absolute() || !real_dir(&registered){return None}
    let root=fs::canonicalize(&config.avd_root).ok()?;
    let canonical=fs::canonicalize(&directory).ok()?;
    if canonical.parent()!=Some(root.as_path()) || fs::canonicalize(registered).ok()?!=canonical {return None}
    let properties=read_small(&directory.join("config.ini"))?;
    let relative=setting(&properties,"image.sysdir.1")?.replace('\\',"/");
    if relative.trim_end_matches('/')!=IMAGE_RELATIVE{return None}
    Some(ManagedAvdRegistration{runtime:ProvisionedRuntime{avd_root:Some(root),..runtime},writable_avd_dir:canonical})
}

fn directory_entries(config:&ProvisionConfig)->Result<Vec<std::ffi::OsString>,ProvisionError>{
    if !config.avd_root.exists() && fs::symlink_metadata(&config.avd_root).is_err(){return Ok(Vec::new())}
    if !real_dir(&config.avd_root){return Err(err("Managed AVD root is not a regular directory."))}
    let mut entries=Vec::new();
    let directory=fs::read_dir(&config.avd_root).map_err(|_|err("Could not read the app-owned AVD directory."))?;
    for entry in directory {
        if entries.len()>=MAX_AVD_DIRECTORY_ENTRIES{return Err(err("Managed AVD directory contains too many entries; no changes made."))}
        entries.push(entry.map_err(|_|err("Could not read managed AVD entry."))?.file_name());
    }
    Ok(entries)
}

fn action_for(config:&ProvisionConfig, name:&str, entries:&[std::ffi::OsString])->ManagedAvdAction{
    let ini=format!("{name}.ini"); let avd=format!("{name}.avd");
    // Windows names are case insensitive. Do not silently adopt a case alias
    // or an otherwise existing/partial directory on any host.
    let matches:Vec<_>=entries.iter().filter_map(|entry|entry.to_str()).filter(|entry|entry.eq_ignore_ascii_case(&ini)||entry.eq_ignore_ascii_case(&avd)).collect();
    if matches.is_empty(){return ManagedAvdAction::CreateFresh}
    if matches.len()==2 && matches.contains(&ini.as_str()) && matches.contains(&avd.as_str()) {
        if let Some(registration)=exact_managed_registration(config,name){return ManagedAvdAction::ReuseExisting(registration)}
    }
    ManagedAvdAction::BlockedConflict
}

/// Read-only managed directory listing, never discovers external/default AVDs
/// or account names. Only exact compatible registered data directories appear.
pub fn list_managed_avds(config:&ProvisionConfig)->Result<Vec<ManagedAvdRegistration>,ProvisionError>{
    roots_structurally_managed(config)?;
    let entries=directory_entries(config)?;
    let mut registrations=Vec::new();
    for entry in &entries {
        let Some(name)=entry.to_str().and_then(|name|name.strip_suffix(".ini")) else{continue};
        if let ManagedAvdAction::ReuseExisting(registration)=action_for(config,name,&entries){registrations.push(registration)}
    }
    registrations.sort_by(|a,b|a.runtime.avd_name.cmp(&b.runtime.avd_name));
    Ok(registrations)
}

/// Plan all selected profiles before any mutation. A conflict remains visible
/// in the plan and blocks the *entire* provisioning batch until resolved.
pub fn plan_managed_avds(config:&ProvisionConfig,specs:&[ManagedAvdSpec])->Result<ManagedAvdPlan,ProvisionError>{
    roots_structurally_managed(config)?;
    let estimate=estimate_managed_avds(specs)?;
    let existing=directory_entries(config)?;
    let sdk_ready=verified_managed_sdk(config);
    let entries:Vec<_>=specs.iter().map(|spec|ManagedAvdPlanEntry{spec:spec.clone(),action:action_for(config,&spec.name,&existing)}).collect();
    let needs_java_bootstrap=(!sdk_ready || entries.iter().any(|entry|matches!(entry.action,ManagedAvdAction::CreateFresh)))
        && java_candidates(config).iter().find_map(|candidate|java_at(candidate)).is_none();
    Ok(ManagedAvdPlan{entries,sdk_ready,requires_license_review:!sdk_ready,needs_java_bootstrap,estimate})
}

/// Explicit selected AVDs, each using its own fresh writable data or an exact
/// existing registration. The Windows worker installs SDK packages only if
/// needed and expressly authorized; no licenses or account input are answered.
/// Any partial creation is preserved on failure/cancellation, never rolled back
/// by deleting AVD data. Re-plan and retry to reuse completed profiles.
pub fn provision_managed_avds(config:&ProvisionConfig,specs:&[ManagedAvdSpec],cancel:&AtomicBool,progress:impl Fn(ProvisionEvent))->Result<Vec<ManagedAvdInstance>,ProvisionError>{
    provision_managed_avds_with_disk_fallback(config,specs,cancel,None,progress)
}

/// Manual free space applies only when Windows cannot measure it. Never use
/// the reading from the earlier plan as a substitute for this fresh check.
pub fn provision_managed_avds_with_disk_fallback(config:&ProvisionConfig,specs:&[ManagedAvdSpec],cancel:&AtomicBool,manual_gib:Option<u64>,progress:impl Fn(ProvisionEvent))->Result<Vec<ManagedAvdInstance>,ProvisionError>{
    check_cancel(cancel)?;
    let plan=plan_managed_avds(config,specs)?;
    validate_plan_for_provisioning(config,&plan)?;
    #[cfg(windows)]
    { super::windows::provision_many(config,specs,cancel,manual_gib,&progress) }
    #[cfg(not(windows))]
    {
        let _=(progress,manual_gib);
        // Read-only planning tests are portable; no unsupported mutating flow.
        Err(err("Managed multi-AVD provisioning is supported on Windows x64 only."))
    }
}

pub(super) fn validate_plan_for_provisioning(config:&ProvisionConfig,plan:&ManagedAvdPlan)->Result<(),ProvisionError>{
    if plan.entries.iter().any(|entry|matches!(entry.action,ManagedAvdAction::BlockedConflict)) {
        return Err(err("A selected AVD name has an existing incomplete, conflicting or incompatible profile. No selected AVD was overwritten."));
    }
    if plan.requires_license_review && !config.review_licenses { return Err(err("Managed SDK setup requires explicit review and acceptance of the Google SDK download terms and official package-license prompts.")); }
    Ok(())
}

pub(super) fn managed_instance(config:&ProvisionConfig,spec:&ManagedAvdSpec)->Result<ManagedAvdInstance,ProvisionError>{
    let reg=exact_managed_registration(config,&spec.name).ok_or_else(||err("Official AVD Manager did not create an exact compatible managed registration."))?;
    Ok(ManagedAvdInstance{runtime:reg.runtime,writable_avd_dir:reg.writable_avd_dir,memory_mb:spec.memory_mb,cpu_cores:spec.cpu_cores})
}

#[cfg(test)]
mod tests;
