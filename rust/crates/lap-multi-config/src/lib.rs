//! Offline multi-instance configuration and conservative resource planning.
//! No process, SDK install, network, guest capture, account credentials or
//! remote authentication. A file is data, never authority to run anything.
//! The explicit, already-authenticated local owner must separately approve
//! exactly the configured instance IDs before making registry inputs.
#![forbid(unsafe_code)]

use lap_session_registry::{InstanceConfig, InstanceId, OwnerId, RegistryLimits, ResourceBudget};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

pub const CONFIG_VERSION: u8 = 1;
pub const MAX_CONFIG_BYTES: usize = 64 * 1024;
pub const MIN_INSTANCES: usize = 2;
pub const MAX_INSTANCES: usize = 5;
const MIN_MEMORY_MB: u32=3072;
const MAX_MEMORY_MB: u32=8192;
const MAX_CPU_CORES: u8=4;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BudgetConfig {
    pub ram_mib: u32,
    pub cpu_millicores: u32,
}

/// These fields describe local virtual devices, not Google/game identities.
/// The exact data-directory path is supplied explicitly, never inferred from
/// a global AVD search or an account email.
#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct InstanceSpec {
    pub id: String,
    pub avd_name: String,
    pub writable_avd_dir: PathBuf,
    pub memory_mb: u32,
    pub cpu_cores: u8,
    /// Expected discovered private local port only. Omit/null for auto.
    #[serde(default)]
    pub expected_grpc_port: Option<u16>,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MultiConfig {
    pub version: u8,
    pub budget: BudgetConfig,
    pub instances: Vec<InstanceSpec>,
}

/// Optional locally measured or owner-supplied host capacity. This crate does
/// not query a host, hypervisor or network and cannot verify supplied values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct HostCapacity {
    pub ram_mib: Option<u32>,
    pub logical_cpu_cores: Option<u32>,
    pub free_disk_gib: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all="snake_case")]
pub enum HostAssessment {
    Unmeasured,
    BelowRecommended,
    WithinPlanningEstimate,
    InsufficientForConfiguredBudget,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all="snake_case")]
pub enum ResourceWarning {
    HostRamUnmeasured, HostCpuUnmeasured, HostDiskUnmeasured,
    HostRamBelowBudget, HostCpuBelowBudget,
    HostRamBelowRecommended, HostCpuBelowRecommended, HostDiskBelowEstimate,
}

/// Only aggregate public planning numbers; safe to print in a local CLI.
/// No path/ID/account data is included in machine-readable summary output.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MultiSummary {
    pub instance_count: usize,
    pub budget: BudgetConfig,
    pub requested_guest_ram_mib: u32,
    pub requested_guest_cpu_millicores: u32,
    pub recommended_host_ram_mib: u32,
    pub recommended_host_logical_cores: u32,
    pub estimated_free_disk_gib: u32,
    pub supplied_host_capacity: HostCapacity,
    pub host_assessment: HostAssessment,
    pub warnings: Vec<ResourceWarning>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MultiConfigError {
    InvalidFile, ConfigTooLarge, InvalidJson, UnsupportedVersion, InvalidInstanceCount,
    InvalidId, DuplicateId, InvalidAvdName, DuplicateAvdName, InvalidAvdPath,
    DuplicateOrOverlappingRoot, InvalidRegistration, InvalidResourceRequest,
    InvalidBudget, BudgetExceeded, InvalidPort, DuplicatePort, InvalidHostCapacity,
    HostInsufficient, ApprovalMismatch, ChangedRegistration,
}
impl fmt::Display for MultiConfigError {
    fn fmt(&self,f:&mut fmt::Formatter<'_>)->fmt::Result {
        f.write_str(match self {
            Self::InvalidFile=>"Could not open a regular local configuration file.",
            Self::ConfigTooLarge=>"Multi-instance configuration is limited to 64 KiB.",
            Self::InvalidJson=>"Invalid JSON configuration, duplicate or unrecognized field. Only non-secret device fields are accepted.",
            Self::UnsupportedVersion=>"Unsupported multi-instance configuration version.",
            Self::InvalidInstanceCount=>"Explicitly select two to five independent AVDs.",
            Self::InvalidId=>"Use an instance ID of 1–32 lowercase ASCII letters, numbers, underscores or hyphens, beginning with a letter or number.",
            Self::DuplicateId=>"Instance IDs must be distinct.",
            Self::InvalidAvdName=>"Use an AVD name of 1–64 ASCII letters, numbers, underscores or hyphens, beginning with a letter or number.",
            Self::DuplicateAvdName=>"AVD names must be distinct, ignoring letter case.",
            Self::InvalidAvdPath=>"Each instance requires an explicit absolute, existing local writable AVD directory without a symlink or reparse-point alias.",
            Self::DuplicateOrOverlappingRoot=>"Selected writable AVD directories must be distinct and nonoverlapping.",
            Self::InvalidRegistration=>"Each selected directory must have its exact adjacent AVD registration and regular config.ini.",
            Self::InvalidResourceRequest=>"Each AVD requires 3072–8192 MiB RAM in 256 MiB increments and 1–4 virtual CPU cores.",
            Self::InvalidBudget=>"Configure positive total RAM and CPU budgets.",
            Self::BudgetExceeded=>"The sum of all selected instances exceeds the configured RAM or CPU budget.",
            Self::InvalidPort=>"Use an expected discovered port from 1 to 65535, or omit it for private auto-discovery.",
            Self::DuplicatePort=>"Expected discovered gRPC ports must be distinct.",
            Self::InvalidHostCapacity=>"Supplied host RAM and logical CPU counts must be positive.",
            Self::HostInsufficient=>"Supplied host capacity is below the configured simultaneous resource budget.",
            Self::ApprovalMismatch=>"The authenticated local owner must explicitly approve exactly the configured distinct instance IDs.",
            Self::ChangedRegistration=>"An AVD directory or registration changed after planning. Review the configuration again.",
        })
    }
}
impl std::error::Error for MultiConfigError {}

fn path_is_local_absolute(path: &Path) -> bool {
    if !path.is_absolute() || !path.to_str().is_some_and(|s|s.len()<=4096 && !s.chars().any(|c|c.is_control())) || path.parent().is_none() {
        return false;
    }
    if path.components().any(|c| matches!(c,Component::ParentDir|Component::CurDir)){return false}
    #[cfg(windows)]
    {
        use std::path::Prefix;
        // Never initiate UNC/network/device path access from an offline check.
        if !matches!(path.components().next(),Some(Component::Prefix(prefix)) if matches!(prefix.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_))) {return false}
        // Avoid alternate data streams and Win32 reserved syntax.
        if path.components().any(|c|matches!(c,Component::Normal(part) if part.to_string_lossy().contains(':'))){return false}
    }
    true
}
fn path_key(path:&Path)->PathBuf {
    #[cfg(windows)] { PathBuf::from(path.to_string_lossy().to_lowercase()) }
    #[cfg(not(windows))] { path.to_path_buf() }
}
fn overlaps_paths(a:&Path,b:&Path)->bool {
    let a=path_key(a);let b=path_key(b);a.starts_with(&b)||b.starts_with(&a)
}
fn valid_avd_name(name:&str)->bool {
    let upper=name.to_ascii_uppercase();
    let reserved=matches!(upper.as_str(),"CON"|"PRN"|"AUX"|"NUL") || (upper.len()==4 && (upper.starts_with("COM")||upper.starts_with("LPT")) && matches!(upper.as_bytes()[3],b'0'..=b'9'));
    !reserved && !name.is_empty() && name.len()<=64 && name.as_bytes()[0].is_ascii_alphanumeric()
        && name.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'_'|b'-'))
}
fn validate_shape(config:&MultiConfig)->Result<(u32,u32),MultiConfigError>{
    if config.version!=CONFIG_VERSION{return Err(MultiConfigError::UnsupportedVersion)}
    if !(MIN_INSTANCES..=MAX_INSTANCES).contains(&config.instances.len()){return Err(MultiConfigError::InvalidInstanceCount)}
    if config.budget.ram_mib==0 || config.budget.cpu_millicores==0{return Err(MultiConfigError::InvalidBudget)}
    let mut ids=BTreeSet::new();let mut names=BTreeSet::new();let mut ports=BTreeSet::new();let mut paths=Vec::<&Path>::new();
    let mut ram=0u32;let mut cpu=0u32;
    for spec in &config.instances {
        InstanceId::parse(&spec.id).map_err(|_|MultiConfigError::InvalidId)?;
        if !ids.insert(&spec.id){return Err(MultiConfigError::DuplicateId)}
        if !valid_avd_name(&spec.avd_name){return Err(MultiConfigError::InvalidAvdName)}
        if !names.insert(spec.avd_name.to_ascii_lowercase()){return Err(MultiConfigError::DuplicateAvdName)}
        if !path_is_local_absolute(&spec.writable_avd_dir){return Err(MultiConfigError::InvalidAvdPath)}
        if paths.iter().any(|path|overlaps_paths(path,&spec.writable_avd_dir)){return Err(MultiConfigError::DuplicateOrOverlappingRoot)}
        paths.push(&spec.writable_avd_dir);
        if let Some(port)=spec.expected_grpc_port {
            if port==0{return Err(MultiConfigError::InvalidPort)}
            if !ports.insert(port){return Err(MultiConfigError::DuplicatePort)}
        }
        if !(MIN_MEMORY_MB..=MAX_MEMORY_MB).contains(&spec.memory_mb)||spec.memory_mb%256!=0||!(1..=MAX_CPU_CORES).contains(&spec.cpu_cores){return Err(MultiConfigError::InvalidResourceRequest)}
        ram=ram.checked_add(spec.memory_mb).ok_or(MultiConfigError::BudgetExceeded)?;
        cpu=cpu.checked_add(u32::from(spec.cpu_cores)*1000).ok_or(MultiConfigError::BudgetExceeded)?;
    }
    if ram>config.budget.ram_mib || cpu>config.budget.cpu_millicores{return Err(MultiConfigError::BudgetExceeded)}
    Ok((ram,cpu))
}

/// Parse only the strict non-secret schema and validate selected IDs, paths,
/// ports and total simultaneous budget. No filesystem/network is consulted.
pub fn parse_multi_config(bytes:&[u8])->Result<MultiConfig,MultiConfigError>{
    if bytes.len()>MAX_CONFIG_BYTES{return Err(MultiConfigError::ConfigTooLarge)}
    let config=serde_json::from_slice(bytes).map_err(|_|MultiConfigError::InvalidJson)?;
    validate_shape(&config)?;
    Ok(config)
}

fn ordinary_metadata(path:&Path)->Option<Metadata>{
    let md=fs::symlink_metadata(path).ok()?;
    if !ordinary(&md){return None}Some(md)
}
fn ordinary(md:&Metadata)->bool {
    if md.file_type().is_symlink(){return false}
    #[cfg(windows)] {use std::os::windows::fs::MetadataExt;if md.file_attributes()&0x400!=0 {return false}}
    true
}
fn open_regular(path:&Path)->Result<File,MultiConfigError>{
    let before=ordinary_metadata(path).filter(|m|m.is_file()).ok_or(MultiConfigError::InvalidFile)?;
    if before.len()>MAX_CONFIG_BYTES as u64{return Err(MultiConfigError::ConfigTooLarge)}
    let mut options=OpenOptions::new();options.read(true);
    #[cfg(unix)] {use std::os::unix::fs::OpenOptionsExt; options.custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK|libc::O_CLOEXEC);}
    #[cfg(windows)] {use std::os::windows::fs::OpenOptionsExt; options.custom_flags(0x00200000); /* FILE_FLAG_OPEN_REPARSE_POINT */}
    let file=options.open(path).map_err(|_|MultiConfigError::InvalidFile)?;
    let after=file.metadata().map_err(|_|MultiConfigError::InvalidFile)?;
    if !after.is_file() || !ordinary(&after) {return Err(MultiConfigError::InvalidFile)}
    #[cfg(unix)] {use std::os::unix::fs::MetadataExt;if before.dev()!=after.dev()||before.ino()!=after.ino(){return Err(MultiConfigError::InvalidFile)}}
    if after.len()>MAX_CONFIG_BYTES as u64{return Err(MultiConfigError::ConfigTooLarge)}
    Ok(file)
}
fn read_regular(path:&Path)->Result<Vec<u8>,MultiConfigError>{
    let file=open_regular(path)?;let mut bytes=Vec::new();
    file.take((MAX_CONFIG_BYTES+1) as u64).read_to_end(&mut bytes).map_err(|_|MultiConfigError::InvalidFile)?;
    if bytes.len()>MAX_CONFIG_BYTES{return Err(MultiConfigError::ConfigTooLarge)}
    Ok(bytes)
}
/// Read an explicitly selected local file only. A relative filename is resolved
/// against this process's working directory; no implicit search is performed.
/// Unknown fields (including any accidentally supplied secret) are rejected
/// without echoing their name or value. File content is not persisted/logged.
pub fn read_multi_config_file(path:&Path)->Result<MultiConfig,MultiConfigError>{
    let path=if path.is_absolute(){path.to_path_buf()}else{std::env::current_dir().map_err(|_|MultiConfigError::InvalidFile)?.join(path)};
    if !path_is_local_absolute(&path){return Err(MultiConfigError::InvalidFile)}
    parse_multi_config(&read_regular(&path)?)
}

struct RootIdentity {
    canonical:PathBuf,
    #[cfg(unix)] device:u64,
    #[cfg(unix)] inode:u64,
}
impl RootIdentity {
    fn resolve(path:&Path)->Result<Self,MultiConfigError>{
        if !path_is_local_absolute(path)||!ordinary_metadata(path).is_some_and(|md|md.is_dir()) {return Err(MultiConfigError::InvalidAvdPath)}
        let canonical=fs::canonicalize(path).map_err(|_|MultiConfigError::InvalidAvdPath)?;
        if !path_is_local_absolute(&canonical){return Err(MultiConfigError::InvalidAvdPath)}
        let metadata=ordinary_metadata(&canonical).filter(|md|md.is_dir()).ok_or(MultiConfigError::InvalidAvdPath)?;
        #[cfg(unix)] {use std::os::unix::fs::MetadataExt;Ok(Self{canonical,device:metadata.dev(),inode:metadata.ino()})}
        #[cfg(not(unix))] {let _=metadata;Ok(Self{canonical})}
    }
    fn same(&self,other:&Self)->bool {
        if path_key(&self.canonical)!=path_key(&other.canonical){return false}
        #[cfg(unix)]{self.device==other.device&&self.inode==other.inode}
        #[cfg(not(unix))]{true}
    }
    fn overlaps(&self,other:&Self)->bool {
        if overlaps_paths(&self.canonical,&other.canonical){return true}
        #[cfg(unix)]{self.device==other.device&&self.inode==other.inode}
        #[cfg(not(unix))]{false}
    }
}

fn registration_path(text:&str)->Option<&str>{
    let mut paths=text.lines().filter_map(|line|line.split_once('=')).filter(|(k,_)|k.trim()=="path").map(|(_,v)|v.trim());
    let path=paths.next()?;
    paths.next().is_none().then_some(path)
}
fn inspect_registration(spec:&InstanceSpec)->Result<RootIdentity,MultiConfigError>{
    let root=RootIdentity::resolve(&spec.writable_avd_dir)?;
    if !ordinary_metadata(&root.canonical.join("config.ini")).is_some_and(|md|md.is_file()) {return Err(MultiConfigError::InvalidRegistration)}
    let parent=root.canonical.parent().ok_or(MultiConfigError::InvalidRegistration)?;
    let ini=parent.join(format!("{}.ini",spec.avd_name));
    let bytes=read_regular(&ini).map_err(|_|MultiConfigError::InvalidRegistration)?;
    let text=std::str::from_utf8(&bytes).map_err(|_|MultiConfigError::InvalidRegistration)?;
    let registered=PathBuf::from(registration_path(text).ok_or(MultiConfigError::InvalidRegistration)?);
    let binding=RootIdentity::resolve(&registered).map_err(|_|MultiConfigError::InvalidRegistration)?;
    if !root.same(&binding){return Err(MultiConfigError::InvalidRegistration)}
    // No contents of guest userdata, snapshots, app databases or account
    // stores are opened. Only the metadata needed to pin this AVD directory.
    Ok(root)
}

fn make_summary(config:&MultiConfig,host:HostCapacity,ram:u32,cpu:u32)->Result<MultiSummary,MultiConfigError>{
    if host.ram_mib==Some(0)||host.logical_cpu_cores==Some(0){return Err(MultiConfigError::InvalidHostCapacity)}
    let n=config.instances.len() as u32;
    // Same conservative non-benchmark estimate as managed provisioning:
    // 1 GiB per guest overhead + 4 GiB host, 2 logical cores, 12 GiB
    // per guest writable + 10 GiB shared SDK/headroom.
    let recommended_ram=ram+1024*n+4096;let recommended_cpu=cpu/1000+2;let estimated_disk=12*n+10;
    let mut warnings=Vec::new();let mut insufficient=false;let mut below=false;let mut unmeasured=false;
    match host.ram_mib {
        None=>{warnings.push(ResourceWarning::HostRamUnmeasured);unmeasured=true;}
        Some(value) if value<config.budget.ram_mib=>{warnings.push(ResourceWarning::HostRamBelowBudget);insufficient=true;}
        Some(value) if value<recommended_ram=>{warnings.push(ResourceWarning::HostRamBelowRecommended);below=true;}
        _=>(),
    }
    match host.logical_cpu_cores {
        None=>{warnings.push(ResourceWarning::HostCpuUnmeasured);unmeasured=true;}
        Some(value) if u64::from(value)*1000<u64::from(config.budget.cpu_millicores)=>{warnings.push(ResourceWarning::HostCpuBelowBudget);insufficient=true;}
        Some(value) if value<recommended_cpu=>{warnings.push(ResourceWarning::HostCpuBelowRecommended);below=true;}
        _=>(),
    }
    match host.free_disk_gib {
        None=>{warnings.push(ResourceWarning::HostDiskUnmeasured);unmeasured=true;}
        Some(value) if value<u64::from(estimated_disk)=>{warnings.push(ResourceWarning::HostDiskBelowEstimate);below=true;}
        _=>(),
    }
    let host_assessment=if insufficient{HostAssessment::InsufficientForConfiguredBudget}else if below{HostAssessment::BelowRecommended}else if unmeasured{HostAssessment::Unmeasured}else{HostAssessment::WithinPlanningEstimate};
    Ok(MultiSummary{instance_count:config.instances.len(),budget:config.budget,requested_guest_ram_mib:ram,requested_guest_cpu_millicores:cpu,
        recommended_host_ram_mib:recommended_ram,recommended_host_logical_cores:recommended_cpu,estimated_free_disk_gib:estimated_disk,
        supplied_host_capacity:host,host_assessment,warnings})
}

pub struct MultiPlan {
    config:MultiConfig,
    roots:Vec<RootIdentity>,
    summary:MultiSummary,
}
pub struct PlannedInstance<'a> {
    pub spec:&'a InstanceSpec,
    pub canonical_writable_avd_dir:&'a Path,
}
/// Registry inputs only, not a registry or backend. The consumer must still
/// use a trusted backend factory that attests actual process/AVD/auth binding.
pub struct RegistryInput {
    pub limits:RegistryLimits,
    pub instances:Vec<InstanceConfig>,
}
impl MultiPlan {
    pub fn summary(&self)->&MultiSummary{&self.summary}
    pub fn instances(&self)->impl Iterator<Item=PlannedInstance<'_>> {
        self.config.instances.iter().zip(&self.roots).map(|(spec,root)|PlannedInstance{spec,canonical_writable_avd_dir:&root.canonical})
    }
    /// Invoke only after a trusted local caller authenticates the owner, shows
    /// the selected local AVDs/resources, and receives explicit approval for
    /// exactly these IDs. This function is not itself authentication/consent;
    /// never derive approved_ids or owner automatically from a file or bot input.
    /// The actual registry independently validates these inputs and its live
    /// process binding proof before any manual control.
    pub fn approve(&self,owner:OwnerId,approved_ids:&[String])->Result<RegistryInput,MultiConfigError>{
        if self.summary.host_assessment==HostAssessment::InsufficientForConfiguredBudget{return Err(MultiConfigError::HostInsufficient)}
        if approved_ids.len()!=self.config.instances.len(){return Err(MultiConfigError::ApprovalMismatch)}
        let approved:BTreeSet<_>=approved_ids.iter().map(String::as_str).collect();
        let expected:BTreeSet<_>=self.config.instances.iter().map(|spec|spec.id.as_str()).collect();
        if approved.len()!=approved_ids.len()||approved!=expected{return Err(MultiConfigError::ApprovalMismatch)}
        let mut instances=Vec::with_capacity(self.roots.len());
        for (spec,old) in self.config.instances.iter().zip(&self.roots) {
            let new=inspect_registration(spec).map_err(|_|MultiConfigError::ChangedRegistration)?;
            if !old.same(&new){return Err(MultiConfigError::ChangedRegistration)}
            instances.push(InstanceConfig{owner,id:spec.id.clone(),avd_name:spec.avd_name.clone(),avd_root:new.canonical,
                expected_grpc_port:spec.expected_grpc_port,resources:ResourceBudget{ram_mib:spec.memory_mb,cpu_millicores:u32::from(spec.cpu_cores)*1000}});
        }
        Ok(RegistryInput{limits:RegistryLimits{max_slots:self.config.instances.len(),budget:ResourceBudget{ram_mib:self.config.budget.ram_mib,cpu_millicores:self.config.budget.cpu_millicores}},instances})
    }
}

/// Read-only filesystem registration check and simultaneous resource plan. It
/// does not start/stop devices, check hardware acceleration, reserve resources,
/// authenticate a user, validate a token, contact Google or inspect guest data.
pub fn plan_multi_config(config:MultiConfig,host:HostCapacity)->Result<MultiPlan,MultiConfigError>{
    let (ram,cpu)=validate_shape(&config)?;
    let summary=make_summary(&config,host,ram,cpu)?;
    let mut roots=Vec::<RootIdentity>::with_capacity(config.instances.len());
    for spec in &config.instances {
        let root=inspect_registration(spec)?;
        if roots.iter().any(|other|other.overlaps(&root)){return Err(MultiConfigError::DuplicateOrOverlappingRoot)}
        roots.push(root);
    }
    Ok(MultiPlan{config,roots,summary})
}

#[cfg(test)]
mod tests;
