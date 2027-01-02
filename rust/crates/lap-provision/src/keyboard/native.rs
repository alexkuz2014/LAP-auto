use super::*;
use std::io::ErrorKind;
use std::os::windows::{ffi::OsStrExt,fs::{MetadataExt,OpenOptionsExt},io::AsRawHandle};
use winapi::um::{fileapi::{GetFileInformationByHandle,BY_HANDLE_FILE_INFORMATION},winbase::{ReplaceFileW,FILE_FLAG_BACKUP_SEMANTICS,FILE_FLAG_OPEN_REPARSE_POINT},winnt::{FILE_ATTRIBUTE_REPARSE_POINT,FILE_READ_ATTRIBUTES,FILE_SHARE_READ,FILE_SHARE_WRITE,FILE_SHARE_DELETE}};

fn ordinary(f:&File,dir:bool)->Result<(),ProvisionError>{
    let md=f.metadata().map_err(|_|err(BAD))?;
    if md.file_attributes()&FILE_ATTRIBUTE_REPARSE_POINT!=0 || !(if dir {md.is_dir()} else {md.is_file()}) {return Err(err(BAD));}
    if !dir {
        let mut info:BY_HANDLE_FILE_INFORMATION=unsafe{std::mem::zeroed()};
        if unsafe {GetFileInformationByHandle(f.as_raw_handle().cast(),&mut info)}==0 || info.nNumberOfLinks!=1 {return Err(err(BAD));}
    }
    Ok(())
}
fn pin_directories(path:&Path)->Result<Vec<File>,ProvisionError>{
    // Pin each ancestor *without FILE_SHARE_DELETE*, validating the actual
    // opened object before descending. Junctions/links cannot redirect writes.
    let parts:Vec<_>=path.ancestors().collect();
    let mut held=Vec::new();
    for p in parts.into_iter().rev(){
        let f=OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES).share_mode(FILE_SHARE_READ|FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS|FILE_FLAG_OPEN_REPARSE_POINT).open(p).map_err(|_|err(BAD))?;
        ordinary(&f,true)?;held.push(f);
    }
    Ok(held)
}
fn file(path:&Path,share:u32)->Result<File,ProvisionError>{
    let f=OpenOptions::new().read(true).share_mode(share).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path).map_err(|_|err(BUSY))?;ordinary(&f,false)?;Ok(f)
}
fn exclusive(path:&Path)->Result<File,ProvisionError>{
    // No truncation. An emulator holding its (possibly persistent)
    // multiinstance.lock, including read-only instances, conflicts on Windows.
    let f=OpenOptions::new().read(true).write(true).create(true).truncate(false).share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(path).map_err(|_|err(BUSY))?;
    ordinary(&f,false)?;Ok(f)
}
fn read_original(f:&File)->Result<String,ProvisionError>{
    let mut s=String::new();f.take(MAX_METADATA+1).read_to_string(&mut s).map_err(|_|err(BAD))?;
    if s.len() as u64>MAX_METADATA {return Err(err(BAD));} Ok(s)
}
fn wide(p:&Path)->Result<Vec<u16>,ProvisionError>{
    let mut s:Vec<_>=p.as_os_str().encode_wide().collect();if s.contains(&0){return Err(err(BAD))}s.push(0);Ok(s)
}
pub(super) fn enable(c:&ProvisionConfig,r:&ProvisionedRuntime,setup_holds_lock:bool)->Result<(),ProvisionError>{
    if !is_selected(c,r){return Err(err("Внешние профили Android не изменяются."));}
    let dir=c.avd_root.join(format!("{MANAGED_AVD}.avd"));
    let _parents=pin_directories(&dir)?;
    let base=c.avd_root.parent().ok_or_else(||err(BAD))?;
    let _setup=if setup_holds_lock {None}else{Some(exclusive(&base.join("provision.lock"))?)};
    let _reg=file(&c.avd_root.join(format!("{MANAGED_AVD}.ini")),FILE_SHARE_READ)?;
    let profile=exact_profile(c,r)?; if profile!=dir {return Err(err(BAD));}
    let config=dir.join("config.ini");
    let orig=file(&config,FILE_SHARE_READ)?;
    let before=read_original(&orig)?;
    let Some(after)=change(&before)? else{return Ok(())};
    // These are directory/file ownership markers. Never delete stale locks,
    // stop another session, or edit the original on uncertainty.
    for name in ["hardware-qemu.ini.lock","snapshot.lock.lock"] {
        if !matches!(fs::symlink_metadata(dir.join(name)),Err(e) if e.kind()==ErrorKind::NotFound){return Err(err(BUSY));}
    }
    let _instance=exclusive(&dir.join("multiinstance.lock"))?;
    let mut staged=tempfile::Builder::new().prefix(".lap-keyboard-").tempfile_in(&dir).map_err(|_|err(BAD))?;
    staged.write_all(after.as_bytes()).and_then(|_|staged.as_file().sync_all()).map_err(|_|err(BAD))?;
    let staged=staged.into_temp_path();
    // Reserve a new private backup directory, never overwrite a prior backup.
    let backup=tempfile::Builder::new().prefix("lap-keyboard-backup-").tempdir_in(&dir).map_err(|_|err(BAD))?;
    let backup_file=backup.path().join("config.ini");
    let (a,b,bak)=(wide(&config)?,wide(&staged)?,wide(&backup_file)?);
    // A concurrent editor with a live writer makes this read/replace ineligible.
    // Re-check the exact original immediately before the single atomic Replace.
    drop(orig);
    let checked=file(&config,FILE_SHARE_READ|FILE_SHARE_DELETE)?;
    if read_original(&checked)?!=before{return Err(err(BAD));}
    // ReplaceFileW preserves the original ACL and streams. It may require
    // write access to the original; don't keep a share-denying handle across it.
    drop(checked);
    let ok=unsafe{ReplaceFileW(a.as_ptr(),b.as_ptr(),bak.as_ptr(),0,std::ptr::null_mut(),std::ptr::null_mut())};
    // Preserve original even for a partial Windows ReplaceFile failure.
    if backup_file.exists() {let _saved=backup.keep();}
    if ok==0{return Err(err("Windows не подтвердил замену настройки клавиатуры. Существующую резервную копию сохранили."));}
    Ok(())
}
