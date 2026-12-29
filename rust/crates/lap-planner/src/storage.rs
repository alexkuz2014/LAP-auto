//! Versioned, strictly validated local planner snapshots. Authentication and
//! device settings are not part of this format. Unix files must be private;
//! Windows additionally supports an opt-in, feature-gated native DPAPI backend.
use super::{
    valid_alias, valid_label, Audit, Category, Owner, Profile, Task, TaskState,
    MAX_AUDIT, MAX_NEXT_ID, MAX_OWNER_ID, MAX_OWNERS, MAX_PROFILES, MAX_RESOURCES,
    MAX_RESOURCE_AMOUNT, MAX_TASKS, MAX_TIME,
};
use lap_core::ControlError;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io::{self, Write}, path::Path};

const SCHEMA_VERSION: u32 = 2;
const MAX_FILE_BYTES: usize = 8 * 1024 * 1024;
fn err(message: &'static str) -> ControlError { ControlError::new(message) }
fn invalid() -> ControlError { err("Invalid local planner snapshot; existing file was not reset.") }

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiskFile { schema_version: u32, owners: Vec<DiskOwner> }
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiskOwner { id: i64, selected: String, profiles: Vec<DiskProfile> }
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiskProfile {
    name: String,
    next_id: u64,
    tasks: Vec<DiskTask>,
    audit: Vec<DiskAudit>,
    // v1 is a resource-less schema; new v2 files always include this field.
    #[serde(default, deserialize_with = "present_resources", skip_serializing_if = "Option::is_none")]
    resources: Option<Vec<DiskResource>>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiskTask { id: u64, category: String, due: i64, label: String, state: String }
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiskAudit { at: i64, action: String, task: Option<u64> }
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiskResource { name: String, amount: u64 }

// Plain Option<T> treats explicit JSON null like an absent field. In v1
// the field must be absent; in v2 a present field must always be an array.
fn present_resources<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Vec<DiskResource>>, D::Error> {
    Vec::<DiskResource>::deserialize(d).map(Some)
}

fn audit_action(raw: &str) -> Option<&'static str> {
    Some(match raw {
        "task_created" => "task_created", "task_done" => "task_done", "task_cancelled" => "task_cancelled",
        "tasks_archived" => "tasks_archived", "resource_set" => "resource_set", "resource_adjusted" => "resource_adjusted",
        _ => return None,
    })
}

/// The array representation makes duplicate owner/profile/resource/task IDs
/// explicit errors instead of silently overwriting one record with another.
fn decode(bytes: &[u8]) -> Result<BTreeMap<i64, Owner>, ControlError> {
    if bytes.len() > MAX_FILE_BYTES { return Err(err("Local planner snapshot exceeds the size limit.")); }
    let file: DiskFile = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    if !matches!(file.schema_version, 1 | SCHEMA_VERSION) {
        return Err(err("Unsupported local planner schema version; existing file was not reset."));
    }
    if file.owners.len() > MAX_OWNERS { return Err(invalid()); }
    let mut owners = BTreeMap::new();
    for owner in file.owners {
        if !(1..=MAX_OWNER_ID).contains(&owner.id) || !valid_alias(&owner.selected)
            || owner.profiles.is_empty() || owner.profiles.len() > MAX_PROFILES { return Err(invalid()); }
        let mut profiles = BTreeMap::new();
        for profile in owner.profiles {
            if !valid_alias(&profile.name) || profile.next_id > MAX_NEXT_ID
                || profile.tasks.len() > MAX_TASKS || profile.audit.len() > MAX_AUDIT { return Err(invalid()); }
            let mut last_id = 0;
            let mut tasks = Vec::new();
            for task in profile.tasks {
                // Tasks are appended in monotonically increasing ID order;
                // archive removes entries but never resets the counter.
                if task.id <= last_id || task.id > profile.next_id || !(0..=MAX_TIME).contains(&task.due)
                    || !valid_label(&task.label) { return Err(invalid()); }
                last_id = task.id;
                let category = Category::parse(&task.category).ok_or_else(invalid)?;
                let state = match task.state.as_str() {
                    "open" => TaskState::Open, "done" => TaskState::Done, "cancelled" => TaskState::Cancelled,
                    _ => return Err(invalid()),
                };
                tasks.push(Task { id: task.id, category, due: task.due, label: task.label, state });
            }
            let mut audit = Vec::new();
            for event in profile.audit {
                let action = audit_action(&event.action).ok_or_else(invalid)?;
                let task_action = matches!(action, "task_created" | "task_done" | "task_cancelled");
                if (file.schema_version == 1 && matches!(action, "resource_set" | "resource_adjusted"))
                    || !(0..=MAX_TIME).contains(&event.at) || task_action != event.task.is_some()
                    || event.task.is_some_and(|id| id == 0 || id > profile.next_id) { return Err(invalid()); }
                audit.push(Audit { at: event.at, action, task: event.task });
            }
            let mut resources = BTreeMap::new();
            let disk_resources = match (file.schema_version, profile.resources) {
                (1, None) => Vec::new(),
                (SCHEMA_VERSION, Some(values)) => values,
                _ => return Err(invalid()),
            };
            if disk_resources.len() > MAX_RESOURCES { return Err(invalid()); }
            for resource in disk_resources {
                if !valid_alias(&resource.name) || resource.amount > MAX_RESOURCE_AMOUNT
                    || resources.insert(resource.name, resource.amount).is_some() { return Err(invalid()); }
            }
            if profiles.insert(profile.name, Profile { next_id: profile.next_id, tasks, audit, resources }).is_some() {
                return Err(invalid());
            }
        }
        if !profiles.contains_key("default") || !profiles.contains_key(&owner.selected) { return Err(invalid()); }
        if owners.insert(owner.id, Owner { selected: owner.selected, profiles }).is_some() { return Err(invalid()); }
    }
    Ok(owners)
}

struct BoundedWriter(Vec<u8>);
impl Write for BoundedWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.len() > MAX_FILE_BYTES.saturating_sub(self.0.len()) {
            return Err(io::Error::other("planner snapshot exceeds size limit"));
        }
        self.0.extend_from_slice(buf); Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}
fn encode(owners: &BTreeMap<i64, Owner>) -> Result<Vec<u8>, ControlError> {
    let disk = DiskFile {
        schema_version: SCHEMA_VERSION,
        owners: owners.iter().map(|(id, owner)| DiskOwner {
            id: *id, selected: owner.selected.clone(),
            profiles: owner.profiles.iter().map(|(name, profile)| DiskProfile {
                name: name.clone(), next_id: profile.next_id,
                tasks: profile.tasks.iter().map(|task| DiskTask {
                    id: task.id, category: task.category.name().into(), due: task.due, label: task.label.clone(),
                    state: match task.state { TaskState::Open => "open", TaskState::Done => "done", TaskState::Cancelled => "cancelled" }.into(),
                }).collect(),
                audit: profile.audit.iter().map(|a| DiskAudit { at: a.at, action: a.action.into(), task: a.task }).collect(),
                resources: Some(profile.resources.iter().map(|(name, amount)| DiskResource { name: name.clone(), amount: *amount }).collect()),
            }).collect(),
        }).collect(),
    };
    let mut output = BoundedWriter(Vec::new());
    serde_json::to_writer(&mut output, &disk).map_err(|_| err("Could not encode bounded local planner snapshot."))?;
    Ok(output.0)
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::{
        fs::{self, File, Metadata, OpenOptions, Permissions},
        io::Read,
        os::{fd::AsRawFd, unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt}},
        path::{Component, PathBuf},
    };

    pub(crate) struct Storage {
        path: PathBuf,
        lock_path: PathBuf,
        lock: File,
        directory: File,
        expected: Option<Vec<u8>>,
    }
    fn euid() -> u32 { unsafe { libc::geteuid() } }
    fn file_id(metadata: &Metadata) -> (u64, u64) { (metadata.dev(), metadata.ino()) }
    fn private_file(metadata: &Metadata) -> bool {
        metadata.is_file() && metadata.uid() == euid() && metadata.mode() & 0o7777 == 0o600 && metadata.nlink() == 1
    }
    fn checked_parent(path: &Path) -> Result<(PathBuf, Metadata), ControlError> {
        if !path.is_absolute() || path.file_name().and_then(|name|name.to_str()).is_none_or(|name|name.is_empty() || name.len()>180) {
            return Err(err("Use an absolute local planner file path in a private directory."));
        }
        let parent = path.parent().ok_or_else(||err("Local planner parent directory is missing."))?;
        let mut current = PathBuf::new();
        for component in parent.components() {
            match component {
                Component::RootDir => current.push("/"), Component::Normal(name) => current.push(name),
                _ => return Err(err("Unsafe local planner directory path.")),
            }
            let meta = fs::symlink_metadata(&current).map_err(|_|err("Local planner directory is unavailable."))?;
            // Refuse symlink components, untrusted owners, and writable paths
            // except a sticky directory (e.g. /tmp) protecting its own children.
            if meta.file_type().is_symlink() || !meta.is_dir() || (meta.uid()!=0 && meta.uid()!=euid())
                || (meta.mode() & 0o022 != 0 && meta.mode() & 0o1000 == 0) {
                return Err(err("Unsafe local planner directory path."));
            }
        }
        let meta = fs::symlink_metadata(parent).map_err(|_|err("Local planner directory is unavailable."))?;
        if meta.uid()!=euid() || meta.mode() & 0o7777 != 0o700 || !meta.is_dir() {
            return Err(err("Local planner directory must be owned by this user with mode 0700."));
        }
        Ok((parent.to_owned(), meta))
    }
    fn read_checked(path: &Path) -> Result<Option<Vec<u8>>, ControlError> {
        let before = match fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(e) if e.kind()==io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(err("Cannot inspect local planner snapshot.")),
        };
        if !private_file(&before) || before.file_type().is_symlink() {
            return Err(err("Local planner snapshot must be an owned regular mode-0600 file, not a link."));
        }
        if before.len() > MAX_FILE_BYTES as u64 { return Err(err("Local planner snapshot exceeds the size limit.")); }
        let file = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK)
            .open(path).map_err(|_|err("Could not safely read local planner snapshot."))?;
        let after = file.metadata().map_err(|_|err("Could not verify local planner snapshot."))?;
        if !private_file(&after) || file_id(&before)!=file_id(&after) || after.len() > MAX_FILE_BYTES as u64 {
            return Err(err("Local planner snapshot identity or permissions changed."));
        }
        let mut bytes=Vec::new();
        file.take((MAX_FILE_BYTES+1) as u64).read_to_end(&mut bytes).map_err(|_|err("Could not read local planner snapshot."))?;
        if bytes.len()>MAX_FILE_BYTES { return Err(err("Local planner snapshot exceeds the size limit.")); }
        Ok(Some(bytes))
    }
    fn open_lock(path: &Path) -> Result<File,ControlError> {
        let file = match OpenOptions::new().read(true).write(true).create_new(true).mode(0o600)
            .custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK).open(path) {
            Ok(file) => {
                file.set_permissions(Permissions::from_mode(0o600)).map_err(|_|err("Could not make planner lock private."))?;
                file
            }
            Err(e) if e.kind()==io::ErrorKind::AlreadyExists => OpenOptions::new().read(true).write(true)
                .custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK).open(path).map_err(|_|err("Local planner lock is unavailable or unsafe."))?,
            Err(_) => return Err(err("Could not create private local planner lock.")),
        };
        let meta=file.metadata().map_err(|_|err("Could not verify local planner lock."))?;
        if !private_file(&meta) || meta.len()!=0 { return Err(err("Local planner lock must be an owned empty regular mode-0600 file.")); }
        // Nonblocking advisory lock; fail closed if another process owns this
        // same planner. The sidecar stays empty and the OS releases on close.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX|libc::LOCK_NB) } != 0 {
            return Err(err("Local planner file is already in use or locking is unavailable."));
        }
        Ok(file)
    }
    impl Storage {
        pub(crate) fn open(path: &Path) -> Result<(Self,BTreeMap<i64,Owner>), ControlError> {
            let (parent, checked)=checked_parent(path)?;
            let directory=OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY|libc::O_NOFOLLOW)
                .open(&parent).map_err(|_|err("Could not open private local planner directory."))?;
            if file_id(&checked)!=file_id(&directory.metadata().map_err(|_|err("Could not verify local planner directory."))?) {
                return Err(err("Local planner directory identity changed."));
            }
            let lock_path=path.with_file_name(format!("{}.lock",path.file_name().and_then(|n|n.to_str()).ok_or_else(||err("Invalid planner file name."))?));
            let lock=open_lock(&lock_path)?;
            let expected=read_checked(path)?;
            let owners=match &expected { Some(bytes)=>decode(bytes)?, None=>BTreeMap::new() };
            let mut storage=Self { path:path.to_owned(),lock_path,lock,directory,expected };
            storage.verify_paths()?;
            if storage.expected.is_none() { storage.save(&owners)?; }
            Ok((storage,owners))
        }
        fn verify_paths(&self)->Result<PathBuf,ControlError> {
            let (parent,meta)=checked_parent(&self.path)?;
            let directory=self.directory.metadata().map_err(|_|err("Could not verify planner directory."))?;
            if file_id(&meta)!=file_id(&directory) { return Err(err("Local planner directory identity changed.")); }
            let lock_path=fs::symlink_metadata(&self.lock_path).map_err(|_|err("Local planner lock path changed."))?;
            let lock=self.lock.metadata().map_err(|_|err("Could not verify planner lock."))?;
            if !private_file(&lock_path) || !private_file(&lock) || lock_path.len()!=0 || lock.len()!=0 || file_id(&lock_path)!=file_id(&lock) {
                return Err(err("Local planner lock identity or permissions changed."));
            }
            Ok(parent)
        }
        pub(crate) fn save(&mut self, owners:&BTreeMap<i64,Owner>)->Result<(),ControlError> {
            let parent=self.verify_paths()?;
            // An outside edit (even a valid JSON edit) must never be silently
            // overwritten by an older in-memory copy.
            if read_checked(&self.path)?!=self.expected { return Err(err("Local planner snapshot changed outside this session.")); }
            let bytes=encode(owners)?;
            let mut temp=tempfile::Builder::new().prefix(".lap-planner-").tempfile_in(&parent)
                .map_err(|_|err("Could not create private planner staging file."))?;
            temp.as_file().set_permissions(Permissions::from_mode(0o600)).map_err(|_|err("Could not make planner staging file private."))?;
            if !private_file(&temp.as_file().metadata().map_err(|_|err("Could not verify planner staging file."))?) {
                return Err(err("Planner staging file permissions are unsafe."));
            }
            temp.write_all(&bytes).map_err(|_|err("Could not write planner staging file."))?;
            temp.as_file().sync_all().map_err(|_|err("Could not flush planner staging file."))?;
            self.verify_paths()?;
            if read_checked(&self.path)?!=self.expected { return Err(err("Local planner snapshot changed outside this session.")); }
            // A successful same-directory rename is the commit boundary. All
            // fallible preparation happens before it; on new files use
            // no-clobber creation as an additional protection against races.
            if self.expected.is_none() {
                temp.persist_noclobber(&self.path).map_err(|_|err("Could not publish new local planner snapshot."))?;
            } else {
                temp.persist(&self.path).map_err(|_|err("Could not atomically replace local planner snapshot."))?;
            }
            self.expected=Some(bytes);
            // The new snapshot is now committed. Directory fsync is best effort
            // on filesystems that don't support it; do not report rollback
            // after a successful rename and leave memory/disk inconsistent.
            let _=self.directory.sync_all();
            Ok(())
        }
    }
}
#[cfg(unix)]
pub(crate) use unix::Storage;

#[cfg(all(windows, feature = "windows-storage"))]
#[path = "storage_windows.rs"]
mod windows;
#[cfg(all(windows, feature = "windows-storage"))]
pub(crate) use windows::{Storage, default_path as windows_default_path};

#[cfg(not(any(unix, all(windows, feature = "windows-storage"))))]
pub(crate) struct Storage;
#[cfg(not(any(unix, all(windows, feature = "windows-storage"))))]
impl Storage {
    pub(crate) fn open(_: &Path) -> Result<(Self,BTreeMap<i64,Owner>),ControlError> {
        Err(err("Secure local planner file permissions are not implemented on this platform; use memory-only planning."))
    }
    pub(crate) fn save(&mut self, _: &BTreeMap<i64,Owner>) -> Result<(),ControlError> {
        Err(err("Persistent planner storage is unavailable on this platform."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LocalPlanner;
    use serde_json::{json, Value};

    fn sample(version:u32)->Value {
        let mut profile = json!({
            "name":"default", "next_id":1,
            "tasks":[{"id":1,"category":"construction","due":180,"label":"Synthetic task","state":"open"}],
            "audit":[{"at":60,"action":"task_created","task":1}]
        });
        if version>=2 { profile["resources"]=json!([{"name":"grain","amount":100}]); }
        json!({"schema_version":version,"owners":[{"id":1,"selected":"default","profiles":[profile]}]})
    }
    fn decode_json(value:&Value)->Result<BTreeMap<i64,Owner>,ControlError> {
        decode(&serde_json::to_vec(value).unwrap())
    }
    #[test]
    fn schema_roundtrip_and_resource_less_migration() {
        let v2=decode_json(&sample(2)).unwrap();
        let bytes=encode(&v2).unwrap();
        assert!(decode(&bytes).unwrap()==v2);
        let v1=decode_json(&sample(1)).unwrap();
        assert!(v1.get(&1).unwrap().profiles["default"].resources.is_empty());
        let migrated:Value=serde_json::from_slice(&encode(&v1).unwrap()).unwrap();
        assert_eq!(migrated["schema_version"],SCHEMA_VERSION);
        assert_eq!(migrated["owners"][0]["profiles"][0]["resources"],json!([]));
    }
    #[test]
    fn malformed_schema_records_and_version_are_rejected() {
        for field in ["category","state","label","due","id"] {
            let mut value=sample(2);
            let task=&mut value["owners"][0]["profiles"][0]["tasks"][0];
            task[field]=match field {
                "category"=>json!("bad"), "state"=>json!("bad"), "label"=>json!("unsafe\nlabel"),
                "due"=>json!(MAX_TIME+1), _=>json!(0),
            };
            assert!(decode_json(&value).is_err(),"accepted invalid task {field}");
        }
        let mut wrong=sample(3);assert!(decode_json(&wrong).is_err());
        wrong=sample(2);wrong["unexpected"]=json!(true);assert!(decode_json(&wrong).is_err());
        wrong=sample(2);wrong["owners"][0]["id"]=json!(MAX_OWNER_ID+1);assert!(decode_json(&wrong).is_err());
        wrong=sample(2);wrong["owners"][0]["selected"]=json!("missing");assert!(decode_json(&wrong).is_err());
        wrong=sample(2);wrong["owners"][0]["profiles"][0]["next_id"]=json!(MAX_NEXT_ID+1);assert!(decode_json(&wrong).is_err());
        wrong=sample(2);wrong["owners"][0]["profiles"][0]["audit"][0]["action"]=json!("unknown");assert!(decode_json(&wrong).is_err());
        wrong=sample(2);wrong["owners"][0]["profiles"][0]["audit"][0]["task"]=json!(2);assert!(decode_json(&wrong).is_err());
        wrong=sample(2);wrong["owners"][0]["profiles"][0]["resources"][0]["amount"]=json!(MAX_RESOURCE_AMOUNT+1);assert!(decode_json(&wrong).is_err());
        wrong=sample(2);wrong["owners"][0]["profiles"][0].as_object_mut().unwrap().remove("resources");assert!(decode_json(&wrong).is_err());
    }
    #[test]
    fn rejects_credentials_and_mixed_schema_fields() {
        let mut value=sample(2);value["bot_token"]=json!("synthetic-not-a-token");assert!(decode_json(&value).is_err());
        let mut value=sample(2);value["owners"][0]["tracker_api_key"]=json!("synthetic-not-a-key");assert!(decode_json(&value).is_err());
        let mut value=sample(2);value["owners"][0]["profiles"][0]["password"]=json!("synthetic-not-a-password");assert!(decode_json(&value).is_err());
        let mut legacy=sample(1);legacy["owners"][0]["profiles"][0]["resources"]=json!([]);assert!(decode_json(&legacy).is_err());
        let mut legacy=sample(1);legacy["owners"][0]["profiles"][0]["audit"][0]=json!({"at":60,"action":"resource_set","task":null});assert!(decode_json(&legacy).is_err());
    }
    #[test]
    fn duplicate_names_ids_and_record_counts_rejected() {
        let mut value=sample(2);
        let owner=value["owners"][0].clone();
        value["owners"].as_array_mut().unwrap().push(owner);
        assert!(decode_json(&value).is_err());
        for field in ["tasks","resources"] {
            let mut value=sample(2);
            let entries=value["owners"][0]["profiles"][0][field].as_array_mut().unwrap();
            entries.push(entries[0].clone());
            assert!(decode_json(&value).is_err());
        }
        let mut value=sample(2);
        let profiles=value["owners"][0]["profiles"].as_array_mut().unwrap();
        profiles.push(profiles[0].clone());
        assert!(decode_json(&value).is_err());
        let mut value=sample(2);
        let owner=value["owners"][0].clone();
        value["owners"]=Value::Array((0..=MAX_OWNERS).map(|id| {
            let mut owner=owner.clone();owner["id"]=json!(id+1);owner
        }).collect());
        assert!(decode_json(&value).is_err());
    }
    #[test]
    fn memory_default_has_no_storage() { let p=LocalPlanner::default();assert!(!p.is_persistent());assert!(p.handle_at(1,"/plan",1).unwrap().contains("Текущий режим: только память")); }

    #[cfg(unix)]
    mod disk {
        use super::*;
        use std::{fs, path::{Path,PathBuf}, os::unix::fs::{OpenOptionsExt,PermissionsExt,symlink}};
        fn private_dir()->(tempfile::TempDir,PathBuf) {
            let dir=tempfile::tempdir().unwrap();
            let path=dir.path().canonicalize().unwrap();
            fs::set_permissions(&path,fs::Permissions::from_mode(0o700)).unwrap();
            (dir,path)
        }
        fn write_private(path:&Path,bytes:&[u8]) {
            let mut file=fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(path).unwrap();
            file.set_permissions(fs::Permissions::from_mode(0o600)).unwrap();
            file.write_all(bytes).unwrap();
        }
        #[test]
        fn reload_preserves_owner_profile_inventory_and_monotonic_task_ids() {
            let (_dir,parent)=private_dir();let path=parent.join("planner.json");
            {
                let p=LocalPlanner::open(&path).unwrap();assert!(p.is_persistent());assert!(p.handle_at(1,"/plan",1).unwrap().contains("Текущий режим: локальный файл"));
                p.handle_at(1,"/profile alpha",10);p.handle_at(1,"/task_add construction 30 Synthetic alpha",10);
                p.handle_at(1,"/resource_set grain 100",11);
                p.handle_at(2,"/task_add research 2 Synthetic beta",12);
                p.handle_at(1,"/profile other",13);p.handle_at(1,"/resource_set grain 20",13);
                p.handle_at(1,"/profile alpha",14);
            }
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode()&0o777,0o600);
            assert_eq!(fs::metadata(parent.join("planner.json.lock")).unwrap().permissions().mode()&0o777,0o600);
            {
                let p=LocalPlanner::open(&path).unwrap();
                let own=p.handle_at(1,"/tasks",20).unwrap();assert!(own.contains("Synthetic alpha"));assert!(!own.contains("Synthetic beta"));
                let other=p.handle_at(2,"/tasks",20).unwrap();assert!(other.contains("Synthetic beta"));assert!(!other.contains("Synthetic alpha"));
                assert!(p.handle_at(1,"/resources",20).unwrap().contains("grain: 100"));
                p.handle_at(1,"/profile other",20);assert!(p.handle_at(1,"/resources",20).unwrap().contains("grain: 20"));
                p.handle_at(1,"/profile alpha",20);p.handle_at(1,"/task_done 1",21);p.handle_at(1,"/task_archive",22);
            }
            let p=LocalPlanner::open(&path).unwrap();
            assert!(p.handle_at(1,"/task_add shield 2 Fresh",30).unwrap().contains("#2"));
        }
        #[test]
        fn exact_profile_mutation_persists_without_moving_local_selection(){
            let (_dir,parent)=private_dir();let path=parent.join("planner.json");
            {
                let p=LocalPlanner::open(&path).unwrap();p.handle_at(1,"/profile alpha",1);p.handle_at(1,"/profile beta",2);
                assert!(p.handle_profile_at(1,"alpha","/task_add construction 1 LinkedOnly",3).unwrap().contains("#1"));
                assert!(p.handle_at(1,"/profile",4).unwrap().contains("beta"));
                assert!(!p.handle_at(1,"/tasks",4).unwrap().contains("LinkedOnly"));
            }
            let p=LocalPlanner::open(&path).unwrap();assert!(p.handle_at(1,"/profile",5).unwrap().contains("beta"));
            assert!(p.handle_profile_at(1,"alpha","/tasks",5).unwrap().contains("LinkedOnly"));
            assert!(!p.handle_at(1,"/tasks",5).unwrap().contains("LinkedOnly"));
        }
        #[test]
        fn legacy_file_preserved_until_successful_v2_mutation() {
            let (_dir,parent)=private_dir();let path=parent.join("planner.json");
            let bytes=serde_json::to_vec(&sample(1)).unwrap();write_private(&path,&bytes);
            let p=LocalPlanner::open(&path).unwrap();
            assert!(p.handle_at(1,"/tasks",20).unwrap().contains("Synthetic task"));
            assert_eq!(fs::read(&path).unwrap(),bytes);
            assert!(p.handle_at(1,"/resource_set grain 3",20).unwrap().contains("3"));
            let migrated:Value=serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            assert_eq!(migrated["schema_version"],SCHEMA_VERSION);
            assert_eq!(migrated["owners"][0]["profiles"][0]["resources"][0]["amount"],3);
            assert_eq!(migrated["owners"][0]["profiles"][0]["tasks"][0]["label"],"Synthetic task");
        }
        #[test]
        fn invalid_or_future_snapshot_is_not_reset() {
            let (_dir,parent)=private_dir();let path=parent.join("planner.json");
            let data=serde_json::to_vec(&sample(999)).unwrap();write_private(&path,&data);
            assert!(LocalPlanner::open(&path).is_err());assert_eq!(fs::read(&path).unwrap(),data);
            fs::write(&path,b"not valid json").unwrap();
            assert!(LocalPlanner::open(&path).is_err());assert_eq!(fs::read(&path).unwrap(),b"not valid json");
        }
        #[test]
        fn explicit_null_inventory_never_opens_or_migrates() {
            for version in [1, 2] {
                let (_dir, parent) = private_dir();
                let path = parent.join("planner.json");
                let mut document = sample(version);
                document["owners"][0]["profiles"][0]["resources"] = Value::Null;
                let original = serde_json::to_vec(&document).unwrap();
                write_private(&path, &original);
                assert!(LocalPlanner::open(&path).is_err(), "accepted v{version} null inventory");
                assert_eq!(fs::read(&path).unwrap(), original);
            }
        }
        #[test]
        fn symlinks_hardlinks_and_nonprivate_files_rejected() {
            let (_dir,parent)=private_dir();let path=parent.join("planner.json");let target=parent.join("target.json");
            let data=serde_json::to_vec(&sample(2)).unwrap();write_private(&target,&data);
            symlink(&target,&path).unwrap();assert!(LocalPlanner::open(&path).is_err());
            assert_eq!(fs::read(&target).unwrap(),data);assert!(fs::symlink_metadata(&path).unwrap().file_type().is_symlink());
            fs::remove_file(&path).unwrap();fs::hard_link(&target,&path).unwrap();assert!(LocalPlanner::open(&path).is_err());
            fs::remove_file(&path).unwrap();write_private(&path,&data);
            fs::set_permissions(&path,fs::Permissions::from_mode(0o644)).unwrap();
            assert!(LocalPlanner::open(&path).is_err());assert_eq!(fs::read(&path).unwrap(),data);
            let link=parent.join("alias");symlink(&parent,&link).unwrap();assert!(LocalPlanner::open(&link.join("another.json")).is_err());
            let public=parent.join("public");fs::create_dir(&public).unwrap();fs::set_permissions(&public,fs::Permissions::from_mode(0o755)).unwrap();
            assert!(LocalPlanner::open(&public.join("another.json")).is_err());
        }
        #[test]
        fn concurrent_session_cannot_overwrite_and_invalid_read_does_not_write() {
            let (_dir,parent)=private_dir();let path=parent.join("planner.json");let p=LocalPlanner::open(&path).unwrap();
            assert!(LocalPlanner::open(&path).is_err());
            let initial=fs::read(&path).unwrap();p.handle_at(42,"/tasks",10);p.handle_at(42,"/resource_set bad -1",10);
            assert_eq!(fs::read(&path).unwrap(),initial);
            drop(p);assert!(LocalPlanner::open(&path).is_ok());
        }
        #[test]
        fn external_tamper_causes_failed_save_without_in_memory_mutation() {
            let (_dir,parent)=private_dir();let path=parent.join("planner.json");let p=LocalPlanner::open(&path).unwrap();
            p.handle_at(1,"/task_add construction 30 Keep",10);
            fs::write(&path,b"external tamper").unwrap();
            let result=p.handle_at(1,"/task_add shield 10 Reject",11).unwrap();
            assert!(result.contains("не применены"));
            let tasks=p.handle_at(1,"/tasks",12).unwrap();assert!(tasks.contains("Keep"));assert!(!tasks.contains("Reject"));
            assert_eq!(fs::read(&path).unwrap(),b"external tamper");
        }
        #[test]
        fn permission_failure_keeps_original_snapshot_and_state() {
            let (_dir,parent)=private_dir();let path=parent.join("planner.json");let p=LocalPlanner::open(&path).unwrap();
            p.handle_at(1,"/resource_set grain 100",10);let initial=fs::read(&path).unwrap();
            fs::set_permissions(&path,fs::Permissions::from_mode(0o644)).unwrap();
            assert!(p.handle_at(1,"/resource_adjust grain -10",11).unwrap().contains("не применены"));
            assert!(p.handle_at(1,"/resources",11).unwrap().contains("grain: 100"));
            assert_eq!(fs::read(&path).unwrap(),initial);
        }
        #[test]
        fn rejects_oversized_snapshot_without_reset() {
            let (_dir,parent)=private_dir();let path=parent.join("planner.json");write_private(&path,b"");
            let file=fs::OpenOptions::new().write(true).open(&path).unwrap();file.set_len((MAX_FILE_BYTES+1) as u64).unwrap();
            assert!(LocalPlanner::open(&path).is_err());assert_eq!(fs::metadata(&path).unwrap().len(),(MAX_FILE_BYTES+1) as u64);
        }
    }
    #[cfg(not(any(unix, all(windows, feature = "windows-storage"))))]
    #[test]
    fn nonunix_local_storage_explicitly_fails_closed() {
        assert!(LocalPlanner::open(Path::new("planner.json")).is_err());
        assert!(!LocalPlanner::default().is_persistent());
    }
}
