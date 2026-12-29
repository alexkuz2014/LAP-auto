//! Native Windows storage. Only the OS-provided local app data path is accepted.
//! No path from Telegram, the environment, or a downloaded configuration is used.
//! The feature remains off until Windows-native validation succeeds.
use super::*;
use std::{
    ffi::{OsString, c_void}, fs::File, io::Read, mem::{offset_of, size_of},
    os::windows::{ffi::{OsStrExt, OsStringExt}, io::{AsRawHandle, FromRawHandle, OwnedHandle}},
    path::{Component, PathBuf, Prefix}, ptr::{null, null_mut}, slice,
};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_NO_TOKEN,
        GENERIC_ALL, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, LocalFree},
    Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, EqualSid, GetAce,
        GetSecurityDescriptorControl, GetTokenInformation, INHERIT_ONLY_ACE, IsValidAcl,
        IsValidSid, IsWellKnownSid, OWNER_SECURITY_INFORMATION, PSID, PSECURITY_DESCRIPTOR,
        SE_DACL_PRESENT, SE_DACL_PROTECTED, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
        TokenUser, WinBuiltinAdministratorsSid, WinLocalSystemSid,
        Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT},
        Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG, CRYPT_INTEGER_BLOB,
            CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData},
    },
    Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, CREATE_NEW, CreateDirectoryW, CreateFileW,
        DELETE, FILE_ALL_ACCESS, FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_DELETE_CHILD, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_RENAME_INFO, FILE_SHARE_READ,
        FILE_SHARE_WRITE, FILE_TYPE_DISK, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FILE_WRITE_EA, FileDispositionInfo,
        FileRenameInfo, GetDriveTypeW, GetFileInformationByHandle, GetFileType, GetVolumeInformationW,
        OPEN_EXISTING, READ_CONTROL, SetFileInformationByHandle, WRITE_DAC, WRITE_OWNER},
    System::{Com::CoTaskMemFree, SystemServices::{ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE,
        FILE_PERSISTENT_ACLS}, Threading::{GetCurrentProcess, GetCurrentThread, OpenProcessToken,
        OpenThreadToken}, WindowsProgramming::DRIVE_FIXED},
    UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath},
};

const APP_DIR: &str = "LAP-auto-planner-v1";
const SNAPSHOT: &str = "planner.dpapi";
const LOCK: &str = "planner.lock";
const MAGIC: &[u8] = b"LAP-DPAPI\x01";
const ENTROPY: &[u8] = b"LAP-auto local planner; Windows current-user snapshot; envelope 1";
const MAX_CIPHER: usize = MAX_FILE_BYTES + 64 * 1024;
// TrustedInstaller is the built-in Windows component servicing principal, not
// an ordinary account or a group of unprivileged users.
const TRUSTED_INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";

struct LocalAllocation(*mut c_void);
impl Drop for LocalAllocation {
    fn drop(&mut self) { if !self.0.is_null() { unsafe { LocalFree(self.0); } } }
}
struct TaskAllocation(*mut c_void);
impl Drop for TaskAllocation {
    fn drop(&mut self) { if !self.0.is_null() { unsafe { CoTaskMemFree(self.0); } } }
}
fn raw(handle: &OwnedHandle) -> HANDLE { handle.as_raw_handle() }
fn file_raw(file: &File) -> HANDLE { file.as_raw_handle() }
fn wide(path: &Path) -> Result<Vec<u16>, ControlError> {
    let mut value: Vec<u16> = path.as_os_str().encode_wide().collect();
    // Avoid device namespace and nonstandard long-path interpretation. The
    // stricter component validation runs before paths are used for I/O.
    if value.is_empty() || value.contains(&0) || value.len() >= 260 {
        return Err(err("Windows planner path is unsupported."));
    }
    value.push(0); Ok(value)
}
fn wide_text(value: &str) -> Vec<u16> { value.encode_utf16().chain([0]).collect() }
// Windows APIs return a NUL-terminated allocation; cap scanning as defense in
// depth and do not expose the content in error messages.
unsafe fn from_native_wide(ptr: *const u16, max: usize) -> Result<OsString, ControlError> {
    if ptr.is_null() { return Err(err("Windows native string was unavailable.")); }
    for len in 0..max {
        if unsafe { *ptr.add(len) } == 0 {
            return Ok(OsString::from_wide(unsafe { slice::from_raw_parts(ptr, len) }));
        }
    }
    Err(err("Windows native string was too long."))
}
fn sid_string(sid: PSID) -> Result<String, ControlError> {
    if sid.is_null() || unsafe { IsValidSid(sid) } == 0 { return Err(err("Invalid Windows security identifier.")); }
    let mut ptr = null_mut();
    let result = unsafe { ConvertSidToStringSidW(sid, &mut ptr) };
    let _allocation = LocalAllocation(ptr.cast());
    if result == 0 { return Err(err("Could not inspect Windows security identifier.")); }
    unsafe { from_native_wide(ptr, 256) }?.into_string().map_err(|_|err("Invalid Windows security identifier."))
}

/// The backend is a desktop current-user feature, not an impersonation or
/// service feature. Reject thread impersonation before every save/read session.
fn current_user() -> Result<String, ControlError> {
    let mut thread = null_mut();
    if unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut thread) } != 0 {
        let _owned = unsafe { OwnedHandle::from_raw_handle(thread) };
        return Err(err("Windows impersonation is unsupported for planner storage."));
    }
    if io::Error::last_os_error().raw_os_error() != Some(ERROR_NO_TOKEN as i32) {
        return Err(err("Could not verify the current Windows identity."));
    }
    let mut token = null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(err("Could not open the current Windows identity."));
    }
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut length = 0;
    unsafe { GetTokenInformation(raw(&token), TokenUser, null_mut(), 0, &mut length); }
    if (length as usize) < size_of::<TOKEN_USER>() || length > 4096 {
        return Err(err("Could not read the current Windows identity."));
    }
    // usize alignment accommodates TOKEN_USER's native pointer alignment.
    let mut buffer = vec![0usize; (length as usize).div_ceil(size_of::<usize>())];
    if unsafe { GetTokenInformation(raw(&token), TokenUser, buffer.as_mut_ptr().cast(), length, &mut length) } == 0 {
        return Err(err("Could not read the current Windows identity."));
    }
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    if user.User.Sid.is_null() || unsafe { IsValidSid(user.User.Sid) } == 0
        || unsafe { IsWellKnownSid(user.User.Sid, WinLocalSystemSid) } != 0 {
        return Err(err("Windows planner storage requires an interactive user identity."));
    }
    sid_string(user.User.Sid)
}
fn local_app_data() -> Result<PathBuf, ControlError> {
    let mut ptr = null_mut();
    let hr = unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, 0, null_mut(), &mut ptr) };
    let _alloc = TaskAllocation(ptr.cast());
    if hr != 0 { return Err(err("Windows local app data is unavailable.")); }
    let path = PathBuf::from(unsafe { from_native_wide(ptr, 260) }?);
    checked_components(&path)?;
    Ok(path)
}
pub(crate) fn default_path() -> Result<PathBuf, ControlError> {
    current_user()?;
    Ok(local_app_data()?.join(APP_DIR).join(SNAPSHOT))
}

/// Only an ordinary absolute local drive path with unambiguous components.
/// UNC, device paths, streams, '.', '..', trailing dots/spaces and reparse
/// components are not accepted. The app directory itself is a fixed name.
fn checked_components(path: &Path) -> Result<Vec<PathBuf>, ControlError> {
    wide(path)?;
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else { return Err(err("Windows planner path is not a local drive path.")); };
    if !matches!(prefix.kind(), Prefix::Disk(_)) || !matches!(components.next(), Some(Component::RootDir)) {
        return Err(err("Windows planner path is not a local drive path."));
    }
    let mut current = PathBuf::from(prefix.as_os_str()); current.push("\\");
    let mut paths = vec![current.clone()];
    for component in components {
        let Component::Normal(name) = component else { return Err(err("Invalid Windows planner path component.")); };
        let units: Vec<u16> = name.encode_wide().collect();
        if units.is_empty() || units.iter().any(|c| matches!(*c, 0..=31 | 34 | 42 | 58 | 60 | 62 | 63 | 124))
            || matches!(units.last(), Some(32 | 46)) {
            return Err(err("Invalid Windows planner path component."));
        }
        current.push(name); paths.push(current.clone());
    }
    // `Path::components` normalizes separator and dot syntax. Require the exact
    // reconstruction so no ambiguous normalized form reaches Windows APIs.
    if current.as_os_str() != path.as_os_str() || paths.len() < 2 { return Err(err("Ambiguous Windows planner path.")); }
    Ok(paths)
}
fn verify_local_ntfs(root: &Path) -> Result<u32, ControlError> {
    let root = wide(root)?;
    let mut filesystem = [0u16; 32]; let mut serial = 0; let mut flags = 0;
    if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED
        || unsafe { GetVolumeInformationW(root.as_ptr(), null_mut(), 0, &mut serial, null_mut(), &mut flags, filesystem.as_mut_ptr(), filesystem.len() as u32) } == 0
        || flags & FILE_PERSISTENT_ACLS == 0 || !filesystem.starts_with(&[78,84,70,83,0]) {
        return Err(err("Windows planner storage requires a fixed local NTFS volume with ACLs."));
    }
    Ok(serial)
}
fn native_open(path: &Path, access: u32, sharing: u32, disposition: u32,
    attrs: u32, security: Option<&SECURITY_ATTRIBUTES>) -> io::Result<OwnedHandle> {
    let name = wide(path).map_err(|_|io::Error::other("Invalid Windows planner path"))?;
    let handle = unsafe { CreateFileW(name.as_ptr(), access, sharing, security.map_or(null(), |x|x), disposition,
        attrs | FILE_FLAG_OPEN_REPARSE_POINT, null_mut()) };
    if handle == INVALID_HANDLE_VALUE { Err(io::Error::last_os_error()) }
    else if handle.is_null() { Err(io::Error::other("Invalid Windows file handle")) }
    else { Ok(unsafe { OwnedHandle::from_raw_handle(handle) }) }
}
fn info(handle: HANDLE, directory: bool, volume: u32) -> Result<BY_HANDLE_FILE_INFORMATION, ControlError> {
    let mut meta = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileType(handle) } != FILE_TYPE_DISK
        || unsafe { GetFileInformationByHandle(handle, &mut meta) } == 0
        || meta.dwVolumeSerialNumber != volume
        || meta.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DEVICE) != 0
        || (meta.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != directory
        || (!directory && meta.nNumberOfLinks != 1) {
        return Err(err("Windows planner path is not a permitted local file or directory (links and reparse points are refused)."));
    }
    Ok(meta)
}
type FileId = (u32, u32, u32);
fn identity(meta: &BY_HANDLE_FILE_INFORMATION) -> FileId { (meta.dwVolumeSerialNumber, meta.nFileIndexHigh, meta.nFileIndexLow) }
fn size(meta: &BY_HANDLE_FILE_INFORMATION) -> u64 { (u64::from(meta.nFileSizeHigh)<<32) | u64::from(meta.nFileSizeLow) }

struct PrivateSecurity { _descriptor: LocalAllocation, attrs: SECURITY_ATTRIBUTES }
impl PrivateSecurity {
    fn new(user: &str) -> Result<Self, ControlError> {
        // SDDL user value is an OS-validated SID, not user-entered text.
        let sddl = wide_text(&format!("O:{user}D:P(A;;FA;;;{user})(A;;FA;;;SY)"));
        let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
        let result = unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut descriptor, null_mut()) };
        let allocation = LocalAllocation(descriptor);
        if result == 0 || descriptor.is_null() { return Err(err("Could not create a private Windows security descriptor.")); }
        Ok(Self { _descriptor: allocation, attrs: SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor, bInheritHandle: 0 } })
    }
}
fn trusted_sid(sid: PSID, user: &str) -> Result<bool, ControlError> {
    if sid.is_null() || unsafe { IsValidSid(sid) } == 0 { return Err(err("Invalid Windows ACL principal.")); }
    Ok(unsafe { IsWellKnownSid(sid, WinLocalSystemSid) } != 0 || unsafe { IsWellKnownSid(sid, WinBuiltinAdministratorsSid) } != 0
        || matches!(sid_string(sid)?.as_str(), s if s == user || s == TRUSTED_INSTALLER))
}
fn private_acl(handle: HANDLE, user: &str, strict: bool) -> Result<(), ControlError> {
    let mut owner: PSID = null_mut(); let mut acl: *mut ACL = null_mut(); let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
    let result = unsafe { GetSecurityInfo(handle, SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
        &mut owner, null_mut(), &mut acl, null_mut(), &mut descriptor) };
    let _alloc = LocalAllocation(descriptor);
    if result != 0 || owner.is_null() || acl.is_null() || descriptor.is_null() || unsafe { IsValidAcl(acl) } == 0 {
        return Err(err("Could not verify Windows planner ownership and ACL."));
    }
    if (strict && sid_string(owner)? != user) || (!strict && !trusted_sid(owner, user)?) {
        return Err(err("Windows planner path is not owned by a trusted principal."));
    }
    let mut control = 0; let mut revision = 0;
    if unsafe { GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) } == 0 || control & SE_DACL_PRESENT == 0
        || (strict && control & SE_DACL_PROTECTED == 0) { return Err(err("Windows planner ACL must be verifiable and private.")); }
    let count = u32::from(unsafe { (*acl).AceCount });
    if count > 512 || (strict && count != 2) { return Err(err("Unexpected Windows planner ACL structure.")); }
    let mut user_grant = false; let mut system_grant = false;
    for index in 0..count {
        let mut ptr: *mut c_void = null_mut();
        if unsafe { GetAce(acl, index, &mut ptr) } == 0 || ptr.is_null() { return Err(err("Could not verify Windows planner ACL entry.")); }
        let header = unsafe { &*ptr.cast::<ACE_HEADER>() };
        if !strict && u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0 { continue; }
        if !strict && u32::from(header.AceType) == ACCESS_DENIED_ACE_TYPE { continue; }
        // Unknown/conditional/object ACEs are refused; do not infer access.
        if u32::from(header.AceType) != ACCESS_ALLOWED_ACE_TYPE || (strict && header.AceFlags != 0)
            || usize::from(header.AceSize) < offset_of!(ACCESS_ALLOWED_ACE, SidStart)+8 {
            return Err(err("Unsupported Windows planner ACL entry."));
        }
        let ace = unsafe { &*ptr.cast::<ACCESS_ALLOWED_ACE>() };
        let sid = (&ace.SidStart as *const u32).cast_mut().cast::<c_void>();
        // SID has an 8-byte header and a bounded number of 4-byte subauthorities.
        let parts = usize::from(unsafe { *sid.cast::<u8>().add(1) });
        if offset_of!(ACCESS_ALLOWED_ACE, SidStart)+8+4*parts > usize::from(header.AceSize)
            || unsafe { IsValidSid(sid) } == 0 { return Err(err("Invalid Windows planner ACL principal.")); }
        if strict {
            if ace.Mask != FILE_ALL_ACCESS { return Err(err("Unexpected Windows planner ACL access mask.")); }
            if unsafe { EqualSid(owner, sid) } != 0 && !user_grant { user_grant = true; }
            else if unsafe { IsWellKnownSid(sid, WinLocalSystemSid) } != 0 && !system_grant { system_grant = true; }
            else { return Err(err("Windows planner ACL grants access to an unexpected principal.")); }
        } else {
            // Existing ancestors may allow ordinary users to traverse/read or
            // add a child directory. They may not grant FILE_WRITE_DATA,
            // FILE_WRITE_ATTRIBUTES, delete-child, or security changes: the
            // native reparse FSCTL permits FILE_WRITE_DATA or WRITE_ATTRIBUTES.
            let mutate = DELETE | FILE_DELETE_CHILD | FILE_WRITE_ATTRIBUTES | FILE_WRITE_DATA | FILE_WRITE_EA |
                WRITE_DAC | WRITE_OWNER | GENERIC_ALL | GENERIC_WRITE;
            if ace.Mask & mutate != 0 && !trusted_sid(sid, user)? {
                return Err(err("Windows planner path crosses an untrusted writable ancestor."));
            }
        }
    }
    if strict && !(user_grant && system_grant) { return Err(err("Windows planner private ACL is incomplete.")); }
    Ok(())
}

struct PinnedDirectory { path: PathBuf, handle: OwnedHandle, id: FileId, strict: bool }
fn pin_directory(path: &Path, user: &str, volume: u32, strict: bool) -> Result<PinnedDirectory, ControlError> {
    // Include FILE_LIST_DIRECTORY so this is not a metadata-only open exempt
    // from normal share-mode enforcement. Deny FILE_SHARE_DELETE to protect
    // identities from rename/delete. Attribute changes are not controlled by
    // sharing; separately check ancestor ACLs and reparse state on each handle.
    let handle=native_open(path, FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | READ_CONTROL, FILE_SHARE_READ | FILE_SHARE_WRITE,
        OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, None).map_err(|_|err("Could not open trusted Windows planner directory."))?;
    let meta=info(raw(&handle), true, volume)?; private_acl(raw(&handle), user, strict)?;
    Ok(PinnedDirectory { path:path.to_owned(), id:identity(&meta), handle, strict })
}
impl PinnedDirectory {
    fn verify(&self, user: &str, volume: u32) -> Result<(), ControlError> {
        let meta = info(raw(&self.handle), true, volume)?;
        private_acl(raw(&self.handle), user, self.strict)?;
        let current=pin_directory(&self.path, user, volume, self.strict)?;
        if self.id != identity(&meta) || self.id != current.id { return Err(err("Windows planner directory identity changed.")); }
        Ok(())
    }
}
fn ensure_private_directory(path: &Path, security: &PrivateSecurity) -> Result<(), ControlError> {
    let path=wide(path)?;
    if unsafe { CreateDirectoryW(path.as_ptr(), &security.attrs) } == 0
        && io::Error::last_os_error().raw_os_error()!=Some(ERROR_ALREADY_EXISTS as i32) {
        return Err(err("Could not create private Windows planner directory."));
    }
    // Never repair or rewrite an existing directory's ACL; verify it instead.
    Ok(())
}
fn check_file(handle: HANDLE, user: &str, volume: u32) -> Result<BY_HANDLE_FILE_INFORMATION, ControlError> {
    let meta=info(handle, false, volume)?; private_acl(handle,user,true)?; Ok(meta)
}
fn open_lock(path: &Path, user: &str, volume: u32, security: &PrivateSecurity) -> Result<File, ControlError> {
    let open = |disposition, attrs| native_open(path, GENERIC_READ | GENERIC_WRITE, 0, disposition, FILE_ATTRIBUTE_NORMAL, attrs);
    let handle=match open(CREATE_NEW,Some(&security.attrs)) {
        Ok(h)=>h,
        Err(e) if matches!(e.raw_os_error(),Some(n) if n==ERROR_FILE_EXISTS as i32 || n==ERROR_ALREADY_EXISTS as i32) => open(OPEN_EXISTING,None)
            .map_err(|_|err("Windows planner lock is in use or unavailable."))?,
        Err(_)=>return Err(err("Could not create private Windows planner lock.")),
    };
    let meta=check_file(raw(&handle),user,volume)?;
    if size(&meta)!=0 { return Err(err("Windows planner lock must be empty.")); }
    Ok(File::from(handle))
}
#[derive(PartialEq, Eq)]
struct Snapshot { id:FileId, ciphertext:Vec<u8> }
fn read_snapshot(path: &Path, user: &str, volume: u32) -> Result<Option<Snapshot>, ControlError> {
    let handle=match native_open(path,GENERIC_READ,FILE_SHARE_READ,OPEN_EXISTING,FILE_ATTRIBUTE_NORMAL,None) {
        Ok(h)=>h, Err(e) if e.raw_os_error()==Some(ERROR_FILE_NOT_FOUND as i32)=>return Ok(None),
        Err(_)=>return Err(err("Windows planner snapshot is unavailable or unsafe.")),
    };
    let meta=check_file(raw(&handle),user,volume)?;
    if size(&meta)>MAX_CIPHER as u64 { return Err(err("Encrypted Windows planner snapshot exceeds its size limit.")); }
    let file=File::from(handle); let mut bytes=Vec::new();
    (&file).take((MAX_CIPHER+1) as u64).read_to_end(&mut bytes).map_err(|_|err("Could not read encrypted Windows planner snapshot."))?;
    if bytes.len()>MAX_CIPHER { return Err(err("Encrypted Windows planner snapshot exceeds its size limit.")); }
    let after=check_file(file_raw(&file),user,volume)?;
    if identity(&after)!=identity(&meta) || size(&after)!=bytes.len() as u64 { return Err(err("Windows planner snapshot identity changed.")); }
    Ok(Some(Snapshot { id:identity(&meta),ciphertext:bytes }))
}

fn blob(bytes:&[u8])->CRYPT_INTEGER_BLOB { CRYPT_INTEGER_BLOB { cbData:bytes.len() as u32,pbData:bytes.as_ptr().cast_mut() } }
struct DpapiOutput(CRYPT_INTEGER_BLOB);
impl Drop for DpapiOutput {
    fn drop(&mut self) {
        if !self.0.pbData.is_null() {
            // The crypt32 allocation may contain plaintext. Clear this copy
            // before freeing; the planner's live state necessarily remains in RAM.
            for i in 0..self.0.cbData as usize {
                unsafe { std::ptr::write_volatile(self.0.pbData.add(i),0); }
            }
            unsafe { LocalFree(self.0.pbData.cast()); }
        }
    }
}
fn checked_payload(bytes:&[u8])->Result<&[u8],ControlError> {
    if bytes.len()>MAX_CIPHER { return Err(err("Encrypted Windows planner snapshot exceeds its size limit.")); }
    bytes.strip_prefix(MAGIC).filter(|b|!b.is_empty()).ok_or_else(||err("Unknown Windows planner envelope; existing file was not reset."))
}
fn protect(bytes:&[u8])->Result<Vec<u8>,ControlError> {
    if bytes.len()>MAX_FILE_BYTES { return Err(err("Local planner snapshot exceeds the size limit.")); }
    let mut output=DpapiOutput(CRYPT_INTEGER_BLOB::default());
    // Intentionally *not* CRYPTPROTECT_LOCAL_MACHINE. Optional entropy only
    // separates this application's format, it is not itself a secret.
    if unsafe { CryptProtectData(&blob(bytes),null(),&blob(ENTROPY),null(),null(),CRYPTPROTECT_UI_FORBIDDEN,&mut output.0) }==0
        || output.0.pbData.is_null() || output.0.cbData==0 || output.0.cbData as usize>MAX_CIPHER-MAGIC.len() {
        return Err(err("Could not protect Windows planner snapshot with current-user DPAPI."));
    }
    let mut encrypted=MAGIC.to_vec(); encrypted.extend_from_slice(unsafe { slice::from_raw_parts(output.0.pbData,output.0.cbData as usize) });
    Ok(encrypted)
}
fn unprotect(bytes:&[u8])->Result<Vec<u8>,ControlError> {
    let payload=checked_payload(bytes)?;
    let mut output=DpapiOutput(CRYPT_INTEGER_BLOB::default());
    if unsafe { CryptUnprotectData(&blob(payload),null_mut(),&blob(ENTROPY),null(),null(),CRYPTPROTECT_UI_FORBIDDEN,&mut output.0) }==0
        || output.0.pbData.is_null() || output.0.cbData==0 || output.0.cbData as usize>MAX_FILE_BYTES {
        return Err(err("Windows planner snapshot could not be decrypted for this user; existing file was not reset."));
    }
    Ok(unsafe { slice::from_raw_parts(output.0.pbData,output.0.cbData as usize) }.to_vec())
}
fn clear_plaintext(bytes:&mut [u8]) { for byte in bytes { unsafe { std::ptr::write_volatile(byte,0); } } }

fn random_suffix()->Result<String,ControlError> {
    let mut bytes=[0u8;16];
    if unsafe { BCryptGenRandom(null_mut(),bytes.as_mut_ptr(),bytes.len() as u32,BCRYPT_USE_SYSTEM_PREFERRED_RNG) }!=0 {
        return Err(err("Could not generate private Windows planner staging filename."));
    }
    Ok(bytes.iter().map(|b|format!("{b:02x}")).collect())
}
struct Staging { file:File, published:bool }
impl Drop for Staging {
    fn drop(&mut self) {
        if !self.published {
            let disposition=FILE_DISPOSITION_INFO { DeleteFile:true };
            // Delete only the file referred to by our handle, never an
            // untrusted pathname. If deletion fails, a private encrypted temp
            // can remain; it is not read or recovered from automatically.
            unsafe { SetFileInformationByHandle(file_raw(&self.file),FileDispositionInfo,
                (&disposition as *const FILE_DISPOSITION_INFO).cast(),size_of::<FILE_DISPOSITION_INFO>() as u32); }
        }
    }
}
impl Staging {
    fn create(parent:&Path,security:&PrivateSecurity)->Result<Self,ControlError> {
        for _ in 0..3 {
            let path=parent.join(format!(".lap-planner-{}.tmp",random_suffix()?));
            match native_open(&path,GENERIC_READ|GENERIC_WRITE|DELETE,0,CREATE_NEW,FILE_ATTRIBUTE_NORMAL,Some(&security.attrs)) {
                Ok(handle)=>return Ok(Self{file:File::from(handle),published:false}),
                Err(e) if matches!(e.raw_os_error(),Some(n) if n==ERROR_FILE_EXISTS as i32 || n==ERROR_ALREADY_EXISTS as i32)=>continue,
                Err(_)=>return Err(err("Could not create private Windows planner staging file.")),
            }
        }
        Err(err("Could not create a unique Windows planner staging file."))
    }
    fn publish(&mut self,path:&Path,replace:bool)->Result<(),ControlError> {
        let name=wide(path)?;
        // FILE_RENAME_INFO is a variable-length native buffer. Allocate it
        // with proper alignment and include the UTF-16 terminating NUL. The
        // count excludes that terminator, per the API.
        let offset=offset_of!(FILE_RENAME_INFO,FileName);
        let length=(offset+name.len()*size_of::<u16>()).max(size_of::<FILE_RENAME_INFO>());
        let mut buffer=vec![0usize;length.div_ceil(size_of::<usize>())];
        let rename=buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
        unsafe {
            (*rename).Anonymous.ReplaceIfExists=replace;
            (*rename).RootDirectory=null_mut();
            (*rename).FileNameLength=((name.len()-1)*size_of::<u16>()) as u32;
            std::ptr::copy_nonoverlapping(name.as_ptr(),buffer.as_mut_ptr().cast::<u8>().add(offset).cast(),name.len());
        }
        // Source is the still-open private staging handle. Destination is in
        // the pinned same NTFS directory; no copy or cross-volume fallback.
        if unsafe { SetFileInformationByHandle(file_raw(&self.file),FileRenameInfo,rename.cast(),length as u32) }==0 {
            return Err(err("Could not atomically publish Windows planner snapshot."));
        }
        self.published=true;
        // The rename is the commit boundary. A best-effort flush afterwards
        // cannot be reported as rollback (memory would diverge from disk).
        let _=self.file.sync_all();
        Ok(())
    }
}

pub(crate) struct Storage {
    path:PathBuf, user:String, volume:u32, directories:Vec<PinnedDirectory>, lock:File,
    expected:Option<Snapshot>,
}
impl Storage {
    pub(crate) fn open(path:&Path)->Result<(Self,BTreeMap<i64,Owner>),ControlError> {
        let user=current_user()?;
        let root=local_app_data()?;
        if path.as_os_str()!=root.join(APP_DIR).join(SNAPSHOT).as_os_str() {
            return Err(err("Only the Windows local app data planner path is supported."));
        }
        Self::open_private(&root,APP_DIR,user)
    }
    // The test-only alternative leaf name enables synthetic fixtures without
    // touching a user's real planner. Public callers always use APP_DIR.
    fn open_private(root:&Path,leaf:&str,user:String)->Result<(Self,BTreeMap<i64,Owner>),ControlError> {
        let paths=checked_components(root)?;
        let volume=verify_local_ntfs(&paths[0])?;
        let mut directories=Vec::new();
        for path in paths { directories.push(pin_directory(&path,&user,volume,false)?); }
        let parent=root.join(leaf); let path=parent.join(SNAPSHOT);
        checked_components(&path)?;
        let security=PrivateSecurity::new(&user)?;
        ensure_private_directory(&parent,&security)?;
        directories.push(pin_directory(&parent,&user,volume,true)?);
        let lock=open_lock(&parent.join(LOCK),&user,volume,&security)?;
        let expected=read_snapshot(&path,&user,volume)?;
        let owners=match &expected {
            Some(record)=>{ let mut plaintext=unprotect(&record.ciphertext)?;let decoded=decode(&plaintext);clear_plaintext(&mut plaintext);decoded? }
            None=>BTreeMap::new(),
        };
        let mut storage=Self { path,user,volume,directories,lock,expected };
        storage.verify()?;
        if storage.expected.is_none(){storage.save(&owners)?;}
        Ok((storage,owners))
    }
    fn verify(&self)->Result<(),ControlError> {
        if current_user()?!=self.user { return Err(err("Windows planner identity changed.")); }
        for directory in &self.directories { directory.verify(&self.user,self.volume)?; }
        let lock=check_file(file_raw(&self.lock),&self.user,self.volume)?;
        // Exclusive handle denies opens for data access/deletion until close.
        if size(&lock)!=0 { return Err(err("Windows planner lock changed.")); }
        Ok(())
    }
    pub(crate) fn save(&mut self,owners:&BTreeMap<i64,Owner>)->Result<(),ControlError> {
        self.verify()?;
        if read_snapshot(&self.path,&self.user,self.volume)?!=self.expected { return Err(err("Windows planner snapshot changed outside this session.")); }
        let mut plaintext=encode(owners)?;let result=protect(&plaintext);clear_plaintext(&mut plaintext);let ciphertext=result?;
        let security=PrivateSecurity::new(&self.user)?;
        let parent=self.path.parent().ok_or_else(||err("Windows planner parent is unavailable."))?;
        let mut temp=Staging::create(parent,&security)?;
        let meta=check_file(file_raw(&temp.file),&self.user,self.volume)?;
        temp.file.write_all(&ciphertext).map_err(|_|err("Could not write encrypted Windows planner staging file."))?;
        temp.file.sync_all().map_err(|_|err("Could not flush encrypted Windows planner staging file."))?;
        let after=check_file(file_raw(&temp.file),&self.user,self.volume)?;
        if identity(&meta)!=identity(&after) || size(&after)!=ciphertext.len() as u64 { return Err(err("Windows planner staging file changed.")); }
        self.verify()?;
        if read_snapshot(&self.path,&self.user,self.volume)?!=self.expected { return Err(err("Windows planner snapshot changed outside this session.")); }
        temp.publish(&self.path,self.expected.is_some())?;
        self.expected=Some(Snapshot{id:identity(&after),ciphertext});
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LocalPlanner,PlannerState};
    use std::{fs, sync::Mutex};
    use serde_json::json;

    struct Fixture { root:PathBuf, leaf:String, user:String }
    impl Fixture {
        fn new()->Self { Self { root:local_app_data().unwrap(),leaf:format!("LAP-auto-test-{}",random_suffix().unwrap()),user:current_user().unwrap() } }
        fn parent(&self)->PathBuf { self.root.join(&self.leaf) }
        fn snapshot(&self)->PathBuf { self.parent().join(SNAPSHOT) }
        fn open(&self)->Result<LocalPlanner,ControlError> {
            let (storage,owners)=Storage::open_private(&self.root,&self.leaf,self.user.clone())?;
            Ok(LocalPlanner { state:Mutex::new(PlannerState { owners,storage:Some(storage) }) })
        }
        fn initialize(&self) { drop(self.open().unwrap()); }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            // Only our random test leaf: remove known synthetic files and then
            // the directory. Do not recurse into a replaced directory/link.
            let parent=self.parent();
            // `symlink_metadata` doesn't follow a final reparse point.
            use std::os::windows::fs::MetadataExt;
            if fs::symlink_metadata(&parent).is_ok_and(|m|m.file_attributes()&FILE_ATTRIBUTE_REPARSE_POINT==0) {
                for name in [SNAPSHOT,LOCK,"extra.dpapi"] { let _=fs::remove_file(parent.join(name)); }
            }
            let _=fs::remove_dir(&parent);
        }
    }
    #[test]
    fn windows_path_policy_and_envelope_validation() {
        assert!(checked_components(Path::new(r"C:\Users\Synthetic\AppData\Local")).is_ok());
        for path in [r"C:Users\x",r"\\server\share\x",r"\\?\C:\Users\x",r"\\.\C:\x",r"C:\Users\..\x",
            r"C:\Users\.\x",r"C:\Users\x:stream",r"C:\Users\x.",r"C:\Users\x ",r"C:\Users\\x"] {
            assert!(checked_components(Path::new(path)).is_err(),"accepted {path}");
        }
        for bad in [b"".as_slice(),b"{}",MAGIC,b"LAP-DPAPI\x02example"] { assert!(checked_payload(bad).is_err()); }
        let mut oversized=MAGIC.to_vec();oversized.resize(MAX_CIPHER+1,0);assert!(checked_payload(&oversized).is_err());
        // Public API must not create data in a caller-chosen arbitrary path.
        assert!(LocalPlanner::open(Path::new(r"C:\Users\Synthetic\unexpected.dpapi")).is_err());
    }
    #[test]
    fn windows_dpapi_current_user_and_strict_schema() {
        let plain=encode(&BTreeMap::new()).unwrap();let encrypted=protect(&plain).unwrap();
        assert!(encrypted.starts_with(MAGIC));assert_ne!(encrypted,plain);assert!(unprotect(&encrypted).unwrap()==plain);
        assert!(decode(&unprotect(&encrypted).unwrap()).is_ok());assert!(protect(&vec![0;MAX_FILE_BYTES+1]).is_err());
        let mut broken=encrypted.clone();broken.truncate(broken.len()/2);
        assert!(unprotect(&broken).and_then(|b|decode(&b)).is_err());
        assert!(unprotect(b"{\"schema_version\":2,\"owners\":[]}").is_err());
    }
    #[test]
    fn windows_native_reload_isolation_linked_profile_and_lock() {
        let f=Fixture::new();
        {
            let p=f.open().unwrap();assert!(p.is_persistent());assert!(f.open().is_err());
            assert!(p.handle_at(1,"/profile alpha",1).is_some());assert!(p.handle_at(1,"/profile beta",2).is_some());
            assert!(p.handle_profile_at(1,"alpha","/task_add construction 1 SyntheticLinked",3).unwrap().contains("#1"));
            assert!(p.handle_at(1,"/resource_set grain 45",4).unwrap().contains("45"));
            assert!(p.handle_at(2,"/task_add shield 2 SeparateOwner",4).unwrap().contains("#1"));
            assert!(p.handle_at(1,"/profile",5).unwrap().contains("beta"));
            assert!(!p.handle_at(1,"/tasks",5).unwrap().contains("SyntheticLinked"));
        }
        let ciphertext=fs::read(f.snapshot()).unwrap();assert!(ciphertext.starts_with(MAGIC));
        assert!(!ciphertext.windows(b"SyntheticLinked".len()).any(|x|x==b"SyntheticLinked"));
        let p=f.open().unwrap();assert!(p.handle_at(1,"/profile",6).unwrap().contains("beta"));
        assert!(p.handle_profile_at(1,"alpha","/tasks",6).unwrap().contains("SyntheticLinked"));
        assert!(!p.handle_profile_at(1,"alpha","/tasks",6).unwrap().contains("SeparateOwner"));
        assert!(p.handle_at(1,"/resources",6).unwrap().contains("grain: 45"));
        assert!(p.handle_at(2,"/tasks",6).unwrap().contains("SeparateOwner"));
        let initial=fs::read(f.snapshot()).unwrap();p.handle_at(42,"/tasks",7);p.handle_at(42,"/resource_set bad -1",7);
        assert_eq!(fs::read(f.snapshot()).unwrap(),initial);
    }
    #[test]
    fn windows_native_legacy_migration_and_failure_no_reset() {
        let f=Fixture::new();f.initialize();
        let old=serde_json::to_vec(&json!({"schema_version":1,"owners":[{"id":1,"selected":"default","profiles":[{
            "name":"default","next_id":1,"tasks":[{"id":1,"category":"construction","due":180,"label":"Synthetic legacy","state":"open"}],
            "audit":[{"at":60,"action":"task_created","task":1}]}]}]})).unwrap();
        let protected=protect(&old).unwrap();fs::write(f.snapshot(),&protected).unwrap();
        {
            let p=f.open().unwrap();assert!(p.handle_at(1,"/tasks",20).unwrap().contains("Synthetic legacy"));
            assert_eq!(fs::read(f.snapshot()).unwrap(),protected);
            assert!(p.handle_at(1,"/resource_set grain 3",20).unwrap().contains("3"));
        }
        let updated:serde_json::Value=serde_json::from_slice(&unprotect(&fs::read(f.snapshot()).unwrap()).unwrap()).unwrap();
        assert_eq!(updated["schema_version"],SCHEMA_VERSION);assert_eq!(updated["owners"][0]["profiles"][0]["resources"][0]["amount"],3);
        let mut malformed_legacy:serde_json::Value=serde_json::from_slice(&old).unwrap();
        malformed_legacy["owners"][0]["profiles"][0]["resources"]=serde_json::Value::Null;
        for bad in [b"not encrypted".to_vec(),protect(&serde_json::to_vec(&malformed_legacy).unwrap()).unwrap(),
            protect(b"{\"schema_version\":99,\"owners\":[]}").unwrap(),
            protect(b"{\"schema_version\":2,\"owners\":[],\"token\":\"not-a-token\"}").unwrap()] {
            fs::write(f.snapshot(),&bad).unwrap();assert!(f.open().is_err());assert_eq!(fs::read(f.snapshot()).unwrap(),bad);
        }
    }
    #[test]
    fn windows_native_tamper_and_failed_publish_do_not_change_memory() {
        let f=Fixture::new();let p=f.open().unwrap();
        p.handle_at(1,"/resource_set grain 100",1);
        // Hold the original target open without delete sharing: next rename
        // must fail rather than report success or publish a partial state.
        let handle=native_open(&f.snapshot(),GENERIC_READ,FILE_SHARE_READ,OPEN_EXISTING,FILE_ATTRIBUTE_NORMAL,None).unwrap();
        let old=fs::read(f.snapshot()).unwrap();
        assert!(p.handle_at(1,"/resource_adjust grain -10",2).unwrap().contains("не применены"));
        assert!(p.handle_at(1,"/resources",3).unwrap().contains("grain: 100"));assert_eq!(fs::read(f.snapshot()).unwrap(),old);
        drop(handle);
        fs::write(f.snapshot(),b"external tamper").unwrap();
        assert!(p.handle_at(1,"/resource_adjust grain -20",4).unwrap().contains("не применены"));
        assert!(p.handle_at(1,"/resources",5).unwrap().contains("grain: 100"));assert_eq!(fs::read(f.snapshot()).unwrap(),b"external tamper");
    }
    #[test]
    fn windows_native_identical_bytes_in_another_file_are_not_this_session_snapshot() {
        let f = Fixture::new();
        let planner = f.open().unwrap();
        assert!(planner.handle_at(1, "/resource_set grain 45", 1).unwrap().contains("45"));
        let paths = checked_components(&f.root).unwrap();
        let volume = verify_local_ntfs(&paths[0]).unwrap();
        let read = || read_snapshot(&f.snapshot(), &f.user, volume).unwrap().unwrap();
        let original = read();

        // The second file has the same private ACL and valid ciphertext. It
        // coexists with the original before rename, so NTFS cannot reuse its ID.
        let security = PrivateSecurity::new(&f.user).unwrap();
        let mut replacement = Staging::create(&f.parent(), &security).unwrap();
        replacement.file.write_all(&original.ciphertext).unwrap();
        replacement.file.sync_all().unwrap();
        replacement.publish(&f.snapshot(), true).unwrap();
        drop(replacement);
        let replaced = read();
        assert_ne!(original.id, replaced.id);
        assert_eq!(original.ciphertext, replaced.ciphertext);
        assert!(planner.handle_at(1, "/resource_adjust grain -7", 2).unwrap().contains("не применены"));
        assert!(planner.handle_at(1, "/resources", 3).unwrap().contains("grain: 45"));
        assert!(read() == replaced, "a refused mutation must preserve the replacement");
        drop(planner);
        // A fresh opt-in session can read and mutate it: the previous write
        // failed on identity, not because of malformed bytes, ACLs or sharing.
        let reopened = f.open().unwrap();
        assert!(reopened.handle_at(1, "/resource_adjust grain -7", 4).unwrap().contains("38"));
    }

    #[test]
    fn windows_native_substituted_junction_is_refused_before_any_target_write() {
        use std::{os::windows::fs::MetadataExt, process::Command};
        use windows_sys::Win32::UI::Shell::FOLDERID_System;

        let link = Fixture::new();
        let target = Fixture::new();
        link.initialize();
        fs::rename(link.parent(), target.parent()).unwrap();
        fs::remove_file(target.parent().join(LOCK)).unwrap();
        let original = fs::read(target.snapshot()).unwrap();

        // Resolve cmd.exe from the OS, not PATH or COMSPEC. mklink is a cmd
        // builtin; its only variable arguments are generated ASCII leaf names.
        // In particular, never interpolate the user's LocalAppData into a shell
        // command (it can legitimately contain spaces and shell metacharacters).
        let mut ptr = null_mut();
        let hr = unsafe { SHGetKnownFolderPath(&FOLDERID_System, 0, null_mut(), &mut ptr) };
        let _alloc = TaskAllocation(ptr.cast());
        assert_eq!(hr, 0);
        let cmd = PathBuf::from(unsafe { from_native_wide(ptr, 260) }.unwrap()).join("cmd.exe");
        for name in [&link.leaf, &target.leaf] {
            assert!(name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'));
        }
        let output = Command::new(cmd)
            .current_dir(&link.root)
            .args(["/d", "/v:off", "/c", "mklink", "/j", &link.leaf, &target.leaf])
            .output().unwrap();
        assert!(output.status.success(), "required NTFS junction setup failed: {}", output.status);
        assert_ne!(fs::symlink_metadata(link.parent()).unwrap().file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT, 0);
        // Prove the junction actually points at the known disposable target.
        assert_eq!(fs::canonicalize(link.parent()).unwrap(), fs::canonicalize(target.parent()).unwrap());

        // Do not accept an unrelated failure (e.g. unavailable DPAPI) as
        // coverage of the directory reparse check.
        let rejection = link.open().err().expect("junction accepted");
        assert!(rejection.to_string().contains("links and reparse points are refused"));
        assert!(!target.parent().join(LOCK).try_exists().unwrap());
        assert_eq!(fs::read(target.snapshot()).unwrap(), original);
    }
    #[test]
    fn windows_native_reject_hardlinks_oversize_and_nonprivate_acl() {
        let f=Fixture::new();f.initialize();let path=f.snapshot();let data=fs::read(&path).unwrap();
        let other=f.parent().join("extra.dpapi");fs::hard_link(&path,&other).unwrap();
        assert!(f.open().is_err());assert_eq!(fs::read(&other).unwrap(),data);fs::remove_file(&other).unwrap();
        fs::OpenOptions::new().write(true).open(&path).unwrap().set_len((MAX_CIPHER+1) as u64).unwrap();
        assert!(f.open().is_err());assert_eq!(fs::metadata(&path).unwrap().len(),(MAX_CIPHER+1) as u64);
        // Existing app directory with inherited ACL is never repaired. The
        // fixture root is the actual shell local-app-data folder, not user data.
        let bad=Fixture::new();fs::create_dir(bad.parent()).unwrap();assert!(bad.open().is_err());
        assert!(!bad.snapshot().exists());
    }
    #[test]
    fn windows_native_directory_reparse_rejected_when_symlinks_available() {
        let destination=Fixture::new();destination.initialize();let link=Fixture::new();
        match std::os::windows::fs::symlink_dir(destination.parent(),link.parent()) {
            Ok(())=>{
                let before=fs::read(destination.snapshot()).unwrap();assert!(link.open().is_err());
                assert_eq!(fs::read(destination.snapshot()).unwrap(),before);
            }
            // Standard non-developer accounts may lack SeCreateSymbolicLink.
            // Native release validation must separately include a junction
            // fixture and a second OS user, not treat this skip as a pass.
            Err(e) if e.raw_os_error()==Some(1314)=>eprintln!("SKIP: symlink creation privilege unavailable; release requires explicit junction test"),
            Err(e)=>panic!("synthetic symlink fixture failed: {e}"),
        }
    }
}
