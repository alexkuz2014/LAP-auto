use super::*;
const IMAGE:&str="image.sysdir.1=system-images/android-35/google_apis_playstore/x86_64/\n";
#[test]
fn edits_only_value_or_appends_one_key(){
    let before="; comment\r\nhw.keyboard.lid=no\r\n hw.keyboard =  no  \r\nhw.gpu.mode=auto";
    assert_eq!(change(before).unwrap().unwrap(),before.replace("  no  ","  yes  "));
    for flag in ["yes","1","true","YES"]{assert_eq!(change(&format!("hw.keyboard={flag}")).unwrap(),None);}
    assert_eq!(change("other=x").unwrap().unwrap(),"other=x\nhw.keyboard=yes\n");
    assert_eq!(change("# one\r\nother=2\r\n").unwrap().unwrap(),"# one\r\nother=2\r\nhw.keyboard=yes\r\n");
    assert!(change("hw.keyboard=yes\nhw.keyboard=no").is_err());assert!(change("hw.keyboard=maybe").is_err());
    assert!(change("hw.keyboard=no\0").is_err());assert!(change(&"x".repeat(MAX_METADATA as usize)).is_err());
}
fn sample()->(tempfile::TempDir,ProvisionConfig,ProvisionedRuntime,PathBuf){
    let tmp=tempfile::tempdir().unwrap();let root=tmp.path().join("avd");let dir=root.join("LAP_Auto.avd");fs::create_dir_all(&dir).unwrap();
    let c=ProvisionConfig{sdk_root:tmp.path().join("sdk"),avd_root:root.clone(),review_licenses:false,java_home:None};
    let r=ProvisionedRuntime{emulator_path:c.sdk_root.join("emulator").join(exe_name("emulator")),avd_name:MANAGED_AVD.into(),avd_root:Some(root.clone())};
    fs::write(root.join("LAP_Auto.ini"),format!("path={}\n",dir.display())).unwrap();fs::write(dir.join("config.ini"),format!("{IMAGE}hw.keyboard=no\n")).unwrap();(tmp,c,r,dir)
}
#[test]
fn inspection_is_exact_and_read_only(){
    let(_tmp,c,r,dir)=sample();let cfg=dir.join("config.ini");let original=fs::read(&cfg).unwrap();
    assert_eq!(state(&c,&r),ManagedKeyboardState::NeedsEnable);assert_eq!(fs::read(&cfg).unwrap(),original);
    assert_eq!(fs::read_dir(&dir).unwrap().count(),1);
    let mut other=r.clone();other.avd_name="My_Studio_Device".into();assert_eq!(state(&c,&other),ManagedKeyboardState::Unmanaged);
    fs::write(&cfg,format!("{IMAGE}hw.keyboard=yes\n")).unwrap();assert_eq!(state(&c,&r),ManagedKeyboardState::Enabled);
    fs::write(&cfg,"image.sysdir.1=system-images/android-35/default/x86_64/\n").unwrap();assert_eq!(state(&c,&r),ManagedKeyboardState::Unavailable);
}
#[cfg(windows)]
#[test]
fn windows_preserves_config_userdata_and_prior_backups(){
    let(_tmp,c,r,dir)=sample();let cfg=dir.join("config.ini");let orig=fs::read(&cfg).unwrap();
    let user=dir.join("userdata-qemu.img");fs::write(&user,b"unrelated").unwrap();
    native::enable(&c,&r,false).unwrap();assert_eq!(state(&c,&r),ManagedKeyboardState::Enabled);
    native::enable(&c,&r,false).unwrap();assert_eq!(fs::read(user).unwrap(),b"unrelated");
    let backups:Vec<_>=fs::read_dir(&dir).unwrap().flatten().filter(|e|e.file_name().to_string_lossy().starts_with("lap-keyboard-backup-")).collect();
    assert_eq!(backups.len(),1);assert_eq!(fs::read(backups[0].path().join("config.ini")).unwrap(),orig);
}
#[cfg(windows)]
#[test]
fn windows_refuses_locked_redirected_and_hardlinked_originals(){
    use std::os::windows::fs::OpenOptionsExt;
    let(tmp,c,r,dir)=sample();let cfg=dir.join("config.ini");let orig=fs::read(&cfg).unwrap();
    let instance=OpenOptions::new().read(true).write(true).create_new(true).share_mode(1).open(dir.join("multiinstance.lock")).unwrap();
    assert!(native::enable(&c,&r,false).is_err());drop(instance);
    fs::create_dir(dir.join("hardware-qemu.ini.lock")).unwrap();assert!(native::enable(&c,&r,false).is_err());fs::remove_dir(dir.join("hardware-qemu.ini.lock")).unwrap();
    let outside=tmp.path().join("unrelated.ini");fs::hard_link(&cfg,&outside).unwrap();assert!(native::enable(&c,&r,false).is_err());fs::remove_file(outside).unwrap();
    fs::write(c.avd_root.join("LAP_Auto.ini"),format!("path={}\n",tmp.path().display())).unwrap();assert!(native::enable(&c,&r,false).is_err());
    assert_eq!(fs::read(cfg).unwrap(),orig);
}

#[cfg(windows)]
#[test]
fn absolute_dos_and_verified_verbatim_spelling_are_the_same_selection(){
    let(_tmp,c,mut r,_)=sample();
    let package=c.sdk_root.join("emulator");fs::create_dir_all(&package).unwrap();fs::write(&r.emulator_path,b"fixture").unwrap();
    r.emulator_path=fs::canonicalize(&r.emulator_path).unwrap();r.avd_root=Some(fs::canonicalize(&c.avd_root).unwrap());
    assert!(is_selected(&c,&r));
    assert_eq!(state(&c,&r),ManagedKeyboardState::NeedsEnable);
}
