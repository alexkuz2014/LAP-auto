//! Bounded, local-only developer diagnostics. No free-form messages, paths,
//! environment values, account names, device/Telegram data or captured output.
use std::{path::Path, time::{SystemTime, UNIX_EPOCH}};

// One vocabulary for both sides of the v1 file format. Keep historical
// spellings here even if a future worker stops emitting them.
macro_rules! log_labels {
    ($name:ident { $($item:ident),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum $name { $($item),+ }
        impl $name {
            pub(crate) const fn label(self) -> &'static str {
                match self { $(Self::$item => stringify!($item)),+ }
            }
            fn recognized(s: &str) -> bool { matches!(s, $(stringify!($item))|+) }
            #[cfg(test)]
            const ALL: &'static [Self] = &[$(Self::$item),+];
        }
    };
}
log_labels! { DevEvent {
    AppStart, SetupDetect, Provision, AccelerationCheck, LaunchRequested,
    LaunchFinished, StopRequested, StopFinished, WorkerExit, AppExit,
    ConsoleSuppression, VisibleStatus, SdkPrerequisite, StartupOutput, VisibleGraphicsRequested, VisibleGraphicsObserved,
} }
log_labels! { DevClass {
    Started, Succeeded, Failed, Cancelled, TimedOut, Unavailable, Rejected,
    AutoGraphics, HostGraphics, SoftwareGraphics, SoftwareAdapterReported, Visible, Headless, Suppressed, Spawn, ExitedEarly, Graphics, AvdLocked,
    AccelUnavailable, HypervisorStartFailed, PrivateChannel, AuthUnavailable, BootTimeout, SdkInvalid,
    ImageMissing, ResourceLimit, Unknown, ProcessLive, NoOwnedProcess, ExitObserved,
    OutputClassified, OutputEmpty, OutputUnclassified, OutputLimited, OutputIncomplete,
} }

const HEADER: &[u8] = b"LAP-auto developer diagnostics v1\n";
const FILE_LIMIT: u64 = 128 * 1024;
const FILE_COUNT: usize = 4;

fn timestamp(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}
fn build_commit() -> &'static str {
    option_env!("GITHUB_SHA")
        .filter(|s| (7..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .unwrap_or("unknown")
}
/// Bounded build label shared by the GUI, CLI and copied incident summaries.
/// It is compiled in, never inferred from paths, runtime environment or user input.
pub(crate) fn short_build_id() -> &'static str {
    let sha = build_commit();
    sha.get(..8).unwrap_or(sha)
}
/// Packaging identity check, not an authenticity/signature check.
pub(crate) fn matches_packaged_commit(expected: &str) -> bool {
    expected.len() == 40 && expected.bytes().all(|b| b.is_ascii_hexdigit()) && expected.eq_ignore_ascii_case(build_commit())
}
fn line(event: DevEvent, classification: DevClass, exit_code: Option<i32>, time: SystemTime) -> String {
    let exit = exit_code.map(|n| n.to_string()).unwrap_or_else(|| "-".into());
    // UNIX epoch seconds are UTC, locale-independent, and easy to compare.
    format!("utc_unix={} version={} build={} event={} class={} exit={}\n",
        timestamp(time), env!("CARGO_PKG_VERSION"), build_commit(), event.label(), classification.label(), exit)
}

#[cfg(windows)]
pub(crate) use native::{DevLog, check_fixture};
#[cfg(not(windows))]
pub(crate) struct DevLog;
#[cfg(not(windows))]
impl DevLog {
    pub(crate) fn open() -> Option<Self> { None }
    pub(crate) fn folder(&self) -> &Path { Path::new("") }
    pub(crate) fn record(&mut self, _: DevEvent, _: DevClass, _: Option<i32>) -> bool { false }
}
#[cfg(not(windows))]
pub(crate) fn check_fixture() -> bool { false }

#[cfg(windows)]
mod native {
    use super::*;
    use std::{ffi::c_void, fs::File, io::{self, Read, Seek, SeekFrom, Write},
        mem::{offset_of, size_of},
        os::windows::{ffi::{OsStrExt, OsStringExt}, io::{AsRawHandle, FromRawHandle, OwnedHandle}},
        path::{Component, PathBuf, Prefix}, ptr::{null, null_mut}, slice};
    use windows_sys::Win32::{
        Foundation::{LocalFree, GENERIC_ALL, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, ERROR_ALREADY_EXISTS, ERROR_NO_TOKEN},
        Security::{ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, EqualSid,
            GetAce, GetSecurityDescriptorControl, GetTokenInformation, INHERIT_ONLY_ACE, IsValidAcl,
            IsValidSid, IsWellKnownSid, OWNER_SECURITY_INFORMATION, PSID, PSECURITY_DESCRIPTOR,
            SE_DACL_PRESENT, SE_DACL_PROTECTED, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
            TokenUser, WinBuiltinAdministratorsSid, WinLocalSystemSid,
            Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT}},
        Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, CREATE_NEW, CreateDirectoryW, CreateFileW,
            DELETE, FILE_ALL_ACCESS, FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_DELETE_CHILD, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TYPE_DISK, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA,
            FILE_WRITE_EA, GetDriveTypeW, GetFileInformationByHandle, GetFileType, GetVolumeInformationW,
            OPEN_EXISTING, READ_CONTROL, WRITE_DAC, WRITE_OWNER},
        System::{Com::CoTaskMemFree, Threading::{GetCurrentProcess, GetCurrentThread, OpenProcessToken, OpenThreadToken}},
        UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath},
    };

    fn raw(handle: &OwnedHandle) -> HANDLE { handle.as_raw_handle() }
    fn wide(path: &Path) -> Option<Vec<u16>> {
        let mut units: Vec<_> = path.as_os_str().encode_wide().collect();
        if units.is_empty() || units.len() >= 260 || units.contains(&0) { return None; }
        units.push(0); Some(units)
    }
    unsafe fn wide_string(ptr: *const u16) -> Option<std::ffi::OsString> {
        if ptr.is_null() { return None; }
        for n in 0..260 {
            if unsafe { *ptr.add(n) } == 0 {
                return Some(std::ffi::OsString::from_wide(unsafe { slice::from_raw_parts(ptr,n) }));
            }
        }
        None
    }
    struct Allocation(*mut c_void);
    impl Drop for Allocation { fn drop(&mut self) { if !self.0.is_null() { unsafe { LocalFree(self.0); } } } }
    fn sid_text(sid: PSID) -> Option<String> {
        if sid.is_null() || unsafe { IsValidSid(sid) } == 0 { return None; }
        let mut ptr = null_mut();
        let result = unsafe { ConvertSidToStringSidW(sid,&mut ptr) };
        let _owned = Allocation(ptr.cast());
        if result == 0 { return None; }
        unsafe { wide_string(ptr) }?.into_string().ok()
    }
    fn current_user() -> Option<String> {
        let mut thread = null_mut();
        if unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut thread) } != 0 {
            let _owned = unsafe { OwnedHandle::from_raw_handle(thread) };
            return None;
        }
        if io::Error::last_os_error().raw_os_error() != Some(ERROR_NO_TOKEN as i32) { return None; }
        let mut token = null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 { return None; }
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        let mut len = 0;
        unsafe { GetTokenInformation(raw(&token), TokenUser, null_mut(), 0, &mut len); }
        if (len as usize) < size_of::<TOKEN_USER>() || len > 4096 { return None; }
        let mut buf = vec![0usize;(len as usize).div_ceil(size_of::<usize>())];
        if unsafe { GetTokenInformation(raw(&token), TokenUser, buf.as_mut_ptr().cast(), len, &mut len) } == 0 { return None; }
        let user = unsafe { &*buf.as_ptr().cast::<TOKEN_USER>() };
        if user.User.Sid.is_null() || unsafe { IsValidSid(user.User.Sid) } == 0 ||
            unsafe { IsWellKnownSid(user.User.Sid, WinLocalSystemSid) } != 0 { return None; }
        sid_text(user.User.Sid)
    }
    fn local_data() -> Option<PathBuf> {
        let mut ptr = null_mut();
        let result = unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, 0, null_mut(), &mut ptr) };
        let path = if result == 0 { unsafe { wide_string(ptr) }.map(PathBuf::from) } else { None };
        if !ptr.is_null() { unsafe { CoTaskMemFree(ptr.cast()); } }
        path
    }
    struct PrivateSecurity { _descriptor: Allocation, attrs: SECURITY_ATTRIBUTES }
    impl PrivateSecurity {
        fn new(user: &str) -> Option<Self> {
            let sddl: Vec<_> = format!("O:{user}D:P(A;;FA;;;{user})(A;;FA;;;SY)").encode_utf16().chain([0]).collect();
            let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
            let result = unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut descriptor, null_mut()) };
            let owned = Allocation(descriptor);
            if result == 0 || descriptor.is_null() { return None; }
            Some(Self { _descriptor: owned, attrs: SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor, bInheritHandle: 0 } })
        }
    }
    fn trusted_sid(sid: PSID,user: &str) -> Option<bool> {
        if sid.is_null() || unsafe { IsValidSid(sid) } == 0 { return None; }
        Some(unsafe { IsWellKnownSid(sid,WinLocalSystemSid) } != 0
            || unsafe { IsWellKnownSid(sid,WinBuiltinAdministratorsSid) } != 0
            || matches!(sid_text(sid)?.as_str(), s if s == user || s == "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464"))
    }
    // Existing parent directories may be readable by others but must not be
    // mutable/reparse-able by untrusted accounts. The log dir/files use exactly
    // two full access ACEs (current user and System), protected from inheritance.
    fn acl(handle: HANDLE, user: &str, strict: bool, require_user_owner: bool) -> Option<()> {
        let mut owner: PSID = null_mut();
        let mut list: *mut ACL = null_mut();
        let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
        let result = unsafe { GetSecurityInfo(handle, SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner, null_mut(), &mut list, null_mut(), &mut descriptor) };
        let _owned = Allocation(descriptor);
        if result != 0 || owner.is_null() || list.is_null() || descriptor.is_null() || unsafe { IsValidAcl(list) } == 0 { return None; }
        if strict || require_user_owner {
            if sid_text(owner)? != user { return None; }
        } else if !trusted_sid(owner,user)? { return None; }
        let mut control = 0; let mut revision = 0;
        if unsafe { GetSecurityDescriptorControl(descriptor,&mut control,&mut revision) } == 0
            || control & SE_DACL_PRESENT == 0 || (strict && control & SE_DACL_PROTECTED == 0) { return None; }
        let count = u32::from(unsafe { (*list).AceCount });
        if count > 512 || (strict && count != 2) { return None; }
        let mut own = false; let mut system = false;
        for i in 0..count {
            let mut ptr = null_mut();
            if unsafe { GetAce(list, i, &mut ptr) } == 0 || ptr.is_null() { return None; }
            let header = unsafe { &*ptr.cast::<ACE_HEADER>() };
            if !strict && (u32::from(header.AceFlags)&INHERIT_ONLY_ACE != 0 || header.AceType == 1) { continue; }
            if header.AceType != 0 || (strict && header.AceFlags != 0)
                || usize::from(header.AceSize) < offset_of!(ACCESS_ALLOWED_ACE,SidStart)+8 { return None; }
            let ace = unsafe { &*ptr.cast::<ACCESS_ALLOWED_ACE>() };
            let sid = (&ace.SidStart as *const u32).cast_mut().cast::<c_void>();
            let count = usize::from(unsafe { *sid.cast::<u8>().add(1) });
            if offset_of!(ACCESS_ALLOWED_ACE,SidStart)+8+4*count > usize::from(header.AceSize)
                || unsafe { IsValidSid(sid) } == 0 { return None; }
            if strict {
                if ace.Mask != FILE_ALL_ACCESS { return None; }
                if unsafe { EqualSid(owner,sid) } != 0 && !own { own = true; }
                else if unsafe { IsWellKnownSid(sid,WinLocalSystemSid) } != 0 && !system { system = true; }
                else { return None; }
            } else {
                let mutate = DELETE | FILE_DELETE_CHILD | FILE_WRITE_ATTRIBUTES | FILE_WRITE_DATA | FILE_WRITE_EA
                    | WRITE_DAC | WRITE_OWNER | GENERIC_ALL | GENERIC_WRITE;
                if ace.Mask & mutate != 0 && !trusted_sid(sid,user)? { return None; }
            }
        }
        (!strict || (own && system)).then_some(())
    }
    fn checked_paths(path: &Path) -> Option<Vec<PathBuf>> {
        wide(path)?;
        let mut parts = path.components();
        let Component::Prefix(prefix) = parts.next()? else { return None; };
        if !matches!(prefix.kind(), Prefix::Disk(_)) || !matches!(parts.next(),Some(Component::RootDir)) { return None; }
        let mut current = PathBuf::from(prefix.as_os_str()); current.push("\\");
        let mut chain = vec![current.clone()];
        for part in parts {
            let Component::Normal(name) = part else { return None; };
            let units: Vec<_> = name.encode_wide().collect();
            if units.is_empty() || units.iter().any(|c| matches!(*c,0..=31|34|42|58|60|62|63|124)) || matches!(units.last(),Some(32|46)) { return None; }
            current.push(name); chain.push(current.clone());
        }
        (current.as_os_str() == path.as_os_str()).then_some(chain)
    }
    fn volume(root:&Path) -> Option<u32> {
        let root = wide(root)?; let mut id=0; let mut flags=0; let mut name=[0u16;16];
        if unsafe { GetDriveTypeW(root.as_ptr()) } != 3 // DRIVE_FIXED
            || unsafe { GetVolumeInformationW(root.as_ptr(),null_mut(),0,&mut id,null_mut(),&mut flags,name.as_mut_ptr(),name.len() as u32) } == 0
            || flags & 8 == 0 || !name.starts_with(&[78,84,70,83,0]) { return None; } // persistent ACLs + NTFS
        Some(id)
    }
    fn open_handle(path:&Path, access:u32, sharing:u32, disposition:u32, flags:u32, security: Option<&PrivateSecurity>) -> Option<OwnedHandle> {
        let name=wide(path)?;
        let handle=unsafe { CreateFileW(name.as_ptr(), access, sharing, security.map_or(null(), |s|&s.attrs),
            disposition, flags|FILE_FLAG_OPEN_REPARSE_POINT, null_mut()) };
        if handle.is_null() || handle==INVALID_HANDLE_VALUE { None } else { Some(unsafe { OwnedHandle::from_raw_handle(handle) }) }
    }
    fn meta(handle:HANDLE, directory:bool, volume:u32)->Option<BY_HANDLE_FILE_INFORMATION>{
        let mut m=BY_HANDLE_FILE_INFORMATION::default();
        if unsafe {GetFileType(handle)} != FILE_TYPE_DISK || unsafe { GetFileInformationByHandle(handle,&mut m) }==0 ||
            m.dwVolumeSerialNumber!=volume || m.dwFileAttributes&(FILE_ATTRIBUTE_REPARSE_POINT|FILE_ATTRIBUTE_DEVICE)!=0
            || (m.dwFileAttributes&FILE_ATTRIBUTE_DIRECTORY !=0)!=directory || (!directory && m.nNumberOfLinks!=1) { return None; }
        Some(m)
    }
    fn size(m:&BY_HANDLE_FILE_INFORMATION)->u64 { (u64::from(m.nFileSizeHigh)<<32)|u64::from(m.nFileSizeLow) }
    struct PinnedDir { handle:OwnedHandle, strict:bool, user_owner:bool }
    impl PinnedDir {
        fn open(path:&Path,user:&str,volume:u32,strict:bool,user_owner:bool)->Option<Self>{
            // Deny deletion/rename of the pinned directories for this session.
            let handle=open_handle(path,FILE_LIST_DIRECTORY|FILE_READ_ATTRIBUTES|READ_CONTROL,FILE_SHARE_READ|FILE_SHARE_WRITE,
                OPEN_EXISTING,FILE_FLAG_BACKUP_SEMANTICS,None)?;
            meta(raw(&handle),true,volume)?;
            acl(raw(&handle),user,strict,user_owner)?;
            Some(Self{handle,strict,user_owner})
        }
        fn verify(&self,user:&str,volume:u32)->Option<()>{
            meta(raw(&self.handle),true,volume)?;
            acl(raw(&self.handle),user,self.strict,self.user_owner)
        }
    }
    fn ensure_dir(path:&Path,security:&PrivateSecurity)->Option<()>{
        let name=wide(path)?;
        if unsafe { CreateDirectoryW(name.as_ptr(),&security.attrs) } == 0
            && io::Error::last_os_error().raw_os_error()!=Some(ERROR_ALREADY_EXISTS as i32) { return None; }
        Some(())
    }
    struct Slot { file:File, index:usize, len:u64 }
    struct Folder { path:PathBuf, user:String, volume:u32, _pins:Vec<PinnedDir> }
    impl Folder {
        fn open(parent:&Path, leaf_base:Option<&str>, user:&str)->Option<Self>{
            let paths=checked_paths(parent)?;
            let volume=volume(&paths[0])?;
            let mut pins=Vec::new();
            for path in &paths {
                pins.push(PinnedDir::open(path,user,volume,false,leaf_base.is_none()&&path==parent)?);
            }
            let security=PrivateSecurity::new(user)?;
            let parent=if let Some(base)=leaf_base {
                let base=parent.join(base); ensure_dir(&base,&security)?;
                pins.push(PinnedDir::open(&base,user,volume,false,false)?);
                base
            } else { parent.to_owned() };
            let path=parent.join("dev");
            checked_paths(&path)?;
            ensure_dir(&path,&security)?;
            pins.push(PinnedDir::open(&path,user,volume,true,true)?);
            Some(Self{path,user:user.into(),volume,_pins:pins})
        }
        fn verify(&self)->Option<()>{
            if current_user().as_deref()!=Some(self.user.as_str()) {return None;}
            for pin in &self._pins { pin.verify(&self.user,self.volume)?; }
            Some(())
        }
        fn validate_file(&self,file:&File)->Option<BY_HANDLE_FILE_INFORMATION>{
            let m=meta(file.as_raw_handle(),false,self.volume)?;
            acl(file.as_raw_handle(),&self.user,true,true)?;
            Some(m)
        }
        fn slot_path(&self,index:usize)->PathBuf { self.path.join(format!("lap-auto-dev-{index}.log")) }
        fn create_slot(&self,index:usize)->Option<Slot>{
            let security=PrivateSecurity::new(&self.user)?;
            let handle=open_handle(&self.slot_path(index),GENERIC_READ|GENERIC_WRITE,FILE_SHARE_READ,
                CREATE_NEW,FILE_ATTRIBUTE_NORMAL,Some(&security))?;
            let mut file=File::from(handle);
            if size(&self.validate_file(&file)?) !=0 {return None;}
            file.write_all(HEADER).ok()?;
            Some(Slot{file,index,len:HEADER.len() as u64})
        }
        fn existing_slot(&self,index:usize)->Option<(Slot,u64)>{
            let handle=open_handle(&self.slot_path(index),GENERIC_READ|GENERIC_WRITE,FILE_SHARE_READ,
                OPEN_EXISTING,FILE_ATTRIBUTE_NORMAL,None)?;
            let mut file=File::from(handle);
            let m=self.validate_file(&file)?;
            let len=size(&m);
            // Never trim an unknown file or one outside our byte bound. A
            // complete app log starts with the exact magic, then our format.
            if len<HEADER.len() as u64 || len>FILE_LIMIT {return None;}
            let mut content=Vec::new();
            (&mut file).take(FILE_LIMIT+1).read_to_end(&mut content).ok()?;
            if content.len() as u64!=len || !valid_log(&content) {return None;}
            let modified=(u64::from(m.ftLastWriteTime.dwHighDateTime)<<32)|u64::from(m.ftLastWriteTime.dwLowDateTime);
            Some((Slot{file,index,len},modified))
        }
        fn next_slot(&self,exclude:Option<usize>)->Option<Slot>{
            self.verify()?;
            for index in 0..FILE_COUNT {
                if Some(index)!=exclude {
                    if let Some(slot)=self.create_slot(index){return Some(slot);}
                }
            }
            // Hold the candidate handles while comparing ages; locked files
            // belonging to another running session and unknown files are skipped.
            let mut candidate:Option<(Slot,u64)>=None;
            for index in 0..FILE_COUNT {
                if Some(index)!=exclude {
                    if let Some(next)=self.existing_slot(index) {
                        if candidate.as_ref().is_none_or(|old|next.1<old.1) {candidate=Some(next);}
                    }
                }
            }
            let (mut slot,_)=candidate?;
            self.verify()?;
            slot.file.seek(SeekFrom::Start(0)).ok()?;
            slot.file.set_len(0).ok()?;
            slot.file.write_all(HEADER).ok()?;
            slot.len=HEADER.len() as u64;
            Some(slot)
        }
    }
    pub(crate) struct DevLog { folder:Folder, slot:Slot, disabled:bool }
    impl DevLog {
        pub(crate) fn open()->Option<Self>{
            let user=current_user()?;
            // Installation must be an ordinary user-owned path with no unsafe
            // ancestor. Shared/program-files installs always use LocalAppData.
            let exe=std::env::current_exe().ok();
            let candidate=exe.as_deref().and_then(Path::parent).and_then(|p|Self::open_at(p,None,&user));
            candidate.or_else(||Self::open_at(&local_data()?,Some("LAP-auto"),&user))
        }
        fn open_at(parent:&Path,base:Option<&str>,user:&str)->Option<Self>{
            let folder=Folder::open(parent,base,user)?;
            let slot=folder.next_slot(None)?;
            Some(Self{folder,slot,disabled:false})
        }
        pub(crate) fn folder(&self)->&Path { &self.folder.path }
        pub(crate) fn record(&mut self,event:DevEvent,classification:DevClass,exit_code:Option<i32>)->bool{
            if self.disabled {return false;}
            let text=line(event,classification,exit_code,SystemTime::now());
            if self.append(text.as_bytes()).is_none() {
                self.disabled=true;
                return false;
            }
            true
        }
        fn append(&mut self,text:&[u8])->Option<()>{
            self.folder.verify()?;
            let m=self.folder.validate_file(&self.slot.file)?;
            if size(&m)!=self.slot.len {return None;}
            if (text.len() as u64).checked_add(self.slot.len)?>FILE_LIMIT {
                self.slot=self.folder.next_slot(Some(self.slot.index))?;
            }
            if self.slot.len.checked_add(text.len() as u64)?>FILE_LIMIT {return None;}
            self.slot.file.write_all(text).ok()?;
            self.slot.len += text.len() as u64;
            // Direct File writes (not buffered); a best effort flush makes
            // logs useful after a failed launch without risking runtime state.
            self.slot.file.flush().ok()
        }
    }

    // Both the native tests and CLI smoke entrypoint use independent, fresh
    // temporary dirs. Never read or remove files from the actual dev directory.
    // SystemTime on Windows can have coarser resolution than parallel test
    // starts. PID + timestamp alone can make two legitimate test fixtures race
    // for the same private directory. Keep CREATE_NEW semantics; never reuse it.
    fn fixture_leaf(at_nanos:u128)->String{
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT:AtomicU64=AtomicU64::new(0);
        format!("LAP-auto-dev-test-{}-{}-{}",std::process::id(),at_nanos,NEXT.fetch_add(1,Ordering::Relaxed))
    }
    struct Fixture(PathBuf);
    impl Fixture {
        fn new()->Option<Self>{
            let user=current_user()?;
            let security=PrivateSecurity::new(&user)?;
            // GetTempPath can return a trailing separator; reconstruct only
            // that trusted input, then still enforce the complete chain policy.
            let root:PathBuf=std::env::temp_dir().components().collect();
            let paths=checked_paths(&root)?;
            let volume=volume(&paths[0])?;
            let mut pins=Vec::new();
            for path in &paths {pins.push(PinnedDir::open(path,&user,volume,false,false)?);}
            let path=root.join(fixture_leaf(SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_nanos()));
            let name=wide(&path)?;
            // Unlike the production leaf, a fixture must not already exist.
            if unsafe{CreateDirectoryW(name.as_ptr(),&security.attrs)}==0{return None;}
            Some(Self(path))
        }
    }
    impl Drop for Fixture{
        fn drop(&mut self){
            // No recursion or following a substituted dev link.
            use std::{fs,os::windows::fs::MetadataExt};
            let dev=self.0.join("dev");
            if fs::symlink_metadata(&self.0).is_ok_and(|m|m.is_dir()&&m.file_attributes()&FILE_ATTRIBUTE_REPARSE_POINT==0) {
                if fs::symlink_metadata(&dev).is_ok_and(|m|m.is_dir()&&m.file_attributes()&FILE_ATTRIBUTE_REPARSE_POINT==0) {
                    for n in 0..FILE_COUNT{let _=fs::remove_file(dev.join(format!("lap-auto-dev-{n}.log")));}
                }
                let _=fs::remove_dir(dev);let _=fs::remove_dir(&self.0);
            }
        }
    }
    // Fixed stage names report a failing assertion without exposing the
    // temporary path, log contents, SID or any other host information.
    #[derive(Debug,PartialEq,Eq)]
    enum FixtureFailure{PrivateTempDirectory,OwnerIdentity,PrivateLogOpen,UnexpectedFolder,
        PrivateWrite,ReadBack,RecordFormat,RecordCount,PrivateContent}
    fn check_fixture_stage()->Result<(),FixtureFailure>{
        use FixtureFailure::*;
        let f=Fixture::new().ok_or(PrivateTempDirectory)?;
        let user=current_user().ok_or(OwnerIdentity)?;
        let mut log=DevLog::open_at(&f.0,None,&user).ok_or(PrivateLogOpen)?;
        if log.folder()!=f.0.join("dev"){return Err(UnexpectedFolder);}
        if !log.record(DevEvent::LaunchFinished,DevClass::ExitedEarly,Some(7)){return Err(PrivateWrite);}
        let path=log.folder.slot_path(log.slot.index);
        drop(log);
        let content=std::fs::read(path).map_err(|_|ReadBack)?;
        let expected=b"event=LaunchFinished class=ExitedEarly exit=7\n";
        if !valid_log(&content)||!content.ends_with(expected){return Err(RecordFormat);}
        if content.iter().filter(|&&b|b==b'\n').count()!=2{return Err(RecordCount);}
        let output=std::str::from_utf8(&content).map_err(|_|RecordFormat)?;
        if output.contains("LAP-auto-dev-test-")||output.contains("token=")||output.contains("password=")||output.contains("PATH="){return Err(PrivateContent);}
        // A fresh file alone would not detect a reader/writer vocabulary drift.
        // Reopening this same private folder must still succeed after four slots.
        for n in 0..=FILE_COUNT {
            let mut session=DevLog::open_at(&f.0,None,&user).ok_or(PrivateLogOpen)?;
            if session.folder()!=f.0.join("dev"){return Err(UnexpectedFolder);}
            let path=session.folder.slot_path(session.slot.index);
            for (event,class,code) in [
                (DevEvent::LaunchFinished,DevClass::ProcessLive,None),
                (DevEvent::VisibleStatus,DevClass::ProcessLive,None),
                (DevEvent::VisibleGraphicsRequested,DevClass::HostGraphics,None),
                (DevEvent::VisibleGraphicsObserved,DevClass::SoftwareAdapterReported,None),
                (DevEvent::VisibleGraphicsObserved,DevClass::Unknown,None),
                (DevEvent::VisibleStatus,DevClass::NoOwnedProcess,None),
                (DevEvent::VisibleStatus,DevClass::Unavailable,None),
                (DevEvent::VisibleStatus,DevClass::ExitObserved,Some(n as i32)),
            ] {
                if !session.record(event,class,code) {return Err(PrivateWrite);}
            }
            drop(session);
            let record=std::fs::read(path).map_err(|_|ReadBack)?;
            let has_event=|row:&[u8]| record.windows(row.len()).any(|window|window==row);
            if !valid_log(&record) || record.len() as u64>FILE_LIMIT ||
                !has_event(b"event=VisibleGraphicsRequested class=HostGraphics exit=-\n") ||
                !has_event(b"event=VisibleGraphicsObserved class=SoftwareAdapterReported exit=-\n") ||
                !has_event(b"event=VisibleGraphicsObserved class=Unknown exit=-\n") ||
                !record.ends_with(format!("event=VisibleStatus class=ExitObserved exit={n}\n").as_bytes()) {
                return Err(RecordFormat);
            }
        }
        Ok(())
    }
    pub(crate) fn check_fixture()->bool{check_fixture_stage().is_ok()}

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::fs;
        #[test]
        fn native_cli_logging_fixture(){assert_eq!(check_fixture_stage(),Ok(()));}
        #[test]
        fn parallel_fixture_names_never_share_a_directory_at_same_clock_tick(){
            let names=std::thread::scope(|scope|{
                (0..8).map(|_|scope.spawn(||(0..32).map(|_|fixture_leaf(0)).collect::<Vec<_>>()))
                    .collect::<Vec<_>>().into_iter().flat_map(|t|t.join().unwrap()).collect::<std::collections::BTreeSet<_>>()
            });
            assert_eq!(names.len(),256);
        }
        #[test]
        fn bounded_rotation_skips_unrelated_slots() {
            let f=Fixture::new().unwrap();let user=current_user().unwrap();
            let mut log=DevLog::open_at(&f.0,None,&user).unwrap();
            assert_eq!(log.folder(),f.0.join("dev"));
            let unrelated=log.folder.slot_path(1);
            let security=PrivateSecurity::new(&user).unwrap();
            let mut file=File::from(open_handle(&unrelated,GENERIC_READ|GENERIC_WRITE,0,CREATE_NEW,FILE_ATTRIBUTE_NORMAL,Some(&security)).unwrap());
            file.write_all(b"unrelated file").unwrap();drop(file);
            let record=line(DevEvent::LaunchFinished,DevClass::Failed,Some(7),SystemTime::now());
            // Public logging checks ACLs on each write; keep the fixture fast
            // while exercising actual rollover by setting a near-full log
            // using repeated valid lines directly on its private retained handle.
            for _ in 0..FILE_COUNT*2 {
                let entries=((FILE_LIMIT-log.slot.len)/record.len() as u64) as usize;
                log.slot.file.write_all(record.repeat(entries).as_bytes()).unwrap();
                log.slot.len+=entries as u64*record.len() as u64;
                assert!(log.record(DevEvent::LaunchFinished,DevClass::Failed,Some(7)));
                assert!(log.slot.len<=FILE_LIMIT);
            }
            assert_eq!(fs::read(unrelated).unwrap(),b"unrelated file");
            drop(log);
            for n in 0..FILE_COUNT{
                let path=f.0.join("dev").join(format!("lap-auto-dev-{n}.log"));
                assert!(fs::metadata(path).unwrap().len()<=FILE_LIMIT);
            }
        }
        #[test]
        fn rejects_existing_nonprivate_folder_and_ambiguous_path(){
            let f=Fixture::new().unwrap();let user=current_user().unwrap();
            fs::create_dir(f.0.join("dev")).unwrap();
            assert!(DevLog::open_at(&f.0,None,&user).is_none());
            assert_eq!(fs::read_dir(f.0.join("dev")).unwrap().count(),0);
            assert!(checked_paths(Path::new(r"\\server\share\dev")).is_none());
            assert!(checked_paths(Path::new(r"C:\x\..\y")).is_none());
            assert!(checked_paths(Path::new(r"C:\x\dev:stream")).is_none());
        }
    }
}

// Rotation accepts only logs containing the exact versioned prefix and
// well-formed fixed-field records, never arbitrary user text.
fn valid_log(bytes:&[u8])->bool {
    let Some(body)=bytes.strip_prefix(HEADER) else{return false;};
    let Ok(body)=std::str::from_utf8(body) else{return false;};
    if !body.is_empty()&&!body.ends_with('\n'){return false;}
    body.lines().all(|line|{
        let mut fields=line.split(' ');
        let Some(t)=fields.next().and_then(|s|s.strip_prefix("utc_unix=")) else{return false;};
        let Some(v)=fields.next().and_then(|s|s.strip_prefix("version=")) else{return false;};
        let Some(b)=fields.next().and_then(|s|s.strip_prefix("build=")) else{return false;};
        let Some(e)=fields.next().and_then(|s|s.strip_prefix("event=")) else{return false;};
        let Some(c)=fields.next().and_then(|s|s.strip_prefix("class=")) else{return false;};
        let Some(x)=fields.next().and_then(|s|s.strip_prefix("exit=")) else{return false;};
        t.parse::<u64>().is_ok() && !v.is_empty() && v.len()<=40 &&
            v.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'.'|b'-'|b'+'))
            && (b=="unknown"||(7..=64).contains(&b.len())&&b.bytes().all(|b|b.is_ascii_hexdigit()))
            && DevEvent::recognized(e) && DevClass::recognized(c)
            && (x=="-"||x.parse::<i32>().is_ok()) && fields.next().is_none()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn v1_labels_roundtrip_and_reject_near_misses() {
        for &event in DevEvent::ALL {
            for &class in DevClass::ALL {
                let mut bytes=HEADER.to_vec();
                bytes.extend(line(event,class,Some(-23),UNIX_EPOCH).bytes());
                assert!(valid_log(&bytes));
            }
        }
        let old="utc_unix=0 version=0.1.0 build=unknown event=LaunchFinished class=Succeeded exit=-\n";
        for (row,expected) in [(old.to_owned(),true),(old.replace("Succeeded","SucceededExtra"),false),
            (old.replace("LaunchFinished","VisibleStatus2"),false),(old.replace("exit=-","exit=path"),false)] {
            let mut bytes=HEADER.to_vec();bytes.extend(row.bytes());assert_eq!(valid_log(&bytes),expected);
        }
    }
    #[test]
    fn fixed_record_contract_and_rotation_magic() {
        let record=line(DevEvent::LaunchFinished,DevClass::Failed,Some(-7),UNIX_EPOCH);
        assert!(record.starts_with("utc_unix=0 version="));
        assert!(record.ends_with("event=LaunchFinished class=Failed exit=-7\n"));
        let mut bytes=HEADER.to_vec();
        assert!(valid_log(&bytes));
        bytes.extend(record.as_bytes());
        assert!(valid_log(&bytes));
        assert!(!valid_log(&bytes[..bytes.len()-1]));
        bytes.extend(b"arbitrary text\n");
        assert!(!valid_log(&bytes));
        assert!(!valid_log(b"unrelated file"));
    }
}
