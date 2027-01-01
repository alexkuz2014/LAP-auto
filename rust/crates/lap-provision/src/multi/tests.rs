use super::*;

fn fixture()->(tempfile::TempDir,ProvisionConfig) {
    let temp=tempfile::tempdir().unwrap();let root=fs::canonicalize(temp.path()).unwrap();
    let config=ProvisionConfig{sdk_root:root.join("sdk"),avd_root:root.join("avd"),java_home:None,review_licenses:false};
    fs::create_dir_all(&config.sdk_root).unwrap();fs::create_dir_all(&config.avd_root).unwrap();
    (temp,config)
}
fn spec(name:&str)->ManagedAvdSpec{ManagedAvdSpec{name:name.into(),memory_mb:3072,cpu_cores:2}}
fn fake_file(path:&Path,bytes:&[u8]){
    fs::create_dir_all(path.parent().unwrap()).unwrap();fs::write(path,bytes).unwrap();
}
fn fake_android_packages(c:&ProvisionConfig){
    let tools=c.sdk_root.join("cmdline-tools/latest");
    for file in ["bin/sdkmanager.bat","bin/avdmanager.bat","lib/sdkmanager-classpath.jar","lib/avdmanager-classpath.jar","source.properties"] {
        fake_file(&tools.join(file),b"fixture, not an executable");
    }
    fake_file(&tools.join(PIN_MARKER),TOOLS_SHA256.as_bytes());
    let emulator=c.sdk_root.join("emulator");
    fake_file(&emulator.join(exe_name("emulator")),b"fixture, not an executable");
    fake_file(&emulator.join(exe_name("emulator-check")),b"fixture, not an executable");
    fake_file(&emulator.join("package.xml"),b"<?xml version='1.0'?><repository><localPackage path='emulator'/></repository>");
    let image=managed_image_dir(c);
    fake_file(&image.join("system.img"),b"fake image");
    fake_file(&image.join("source.properties"),b"SystemImage.TagId=google_apis_playstore\nSystemImage.Abi=x86_64\nAndroidVersion.ApiLevel=35\n");
    fake_file(&image.join("package.xml"),format!("<repository><localPackage path=\"{PLAY_IMAGE}\"/></repository>").as_bytes());
}
fn fake_platform_tools(c:&ProvisionConfig){
    fake_file(&c.sdk_root.join("platform-tools/source.properties"),b"Pkg.Revision=37.0.1\n");
    fake_file(&c.sdk_root.join("platform-tools/package.xml"),b"<repository><localPackage path='platform-tools'/></repository>");
}
fn fake_sdk(c:&ProvisionConfig){fake_android_packages(c);fake_platform_tools(c)}
fn fake_avd(c:&ProvisionConfig,name:&str){
    let dir=c.avd_root.join(format!("{name}.avd"));fs::create_dir(&dir).unwrap();
    fake_file(&c.avd_root.join(format!("{name}.ini")),format!("path={}\n",dir.display()).as_bytes());
    fake_file(&dir.join("config.ini"),format!("image.sysdir.1={IMAGE_RELATIVE}/\n").as_bytes());
    fake_file(&dir.join("userdata-qemu.img"),b"private-symbolic-fixture-preserve");
}

#[test] fn resources_and_names_are_bounded_case_insensitively(){
    let estimate=estimate_managed_avds(&[spec("Account_1"),spec("Account-2")]).unwrap();
    assert_eq!(estimate.guest_ram_mb,6144);assert_eq!(estimate.recommended_host_ram_mb,12288);
    assert_eq!(estimate.guest_cpu_cores,4);assert_eq!(estimate.estimated_free_disk_gib,34);
    assert!(estimate_managed_avds(&[]).is_err());
    let too_many:Vec<_>=(0..6).map(|i|spec(&format!("A{i}"))).collect();assert!(estimate_managed_avds(&too_many).is_err());
    assert!(estimate_managed_avds(&[spec("A"),spec("a")]).is_err());
    for bad in ["-wipe-data","../other","a/b","a\\b","A.B","NUL","com1","a b"] {assert!(spec(bad).validate().is_err())}
    let mut invalid=spec("A");invalid.memory_mb=3073;assert!(invalid.validate().is_err());
    invalid.memory_mb=4096;invalid.cpu_cores=0;assert!(invalid.validate().is_err());
}
#[test] fn plan_metadata_reuse_and_fresh_without_mutation(){
    let (_temp,c)=fixture();fake_sdk(&c);fake_avd(&c,"LAP_Auto");
    assert!(verified_managed_sdk(&c));
    let plan=plan_managed_avds(&c,&[spec("LAP_Auto"),spec("Second")]).unwrap();
    assert!(plan.sdk_ready);assert!(!plan.requires_license_review);
    assert!(matches!(plan.entries[0].action,ManagedAvdAction::ReuseExisting(_)));
    assert_eq!(plan.entries[1].action,ManagedAvdAction::CreateFresh);
    let listed=list_managed_avds(&c).unwrap();assert_eq!(listed.len(),1);
    assert_eq!(listed[0].writable_avd_dir,fs::canonicalize(c.avd_root.join("LAP_Auto.avd")).unwrap());
    assert!(!c.avd_root.join("Second.avd").exists());
    assert_eq!(fs::read(c.avd_root.join("LAP_Auto.avd/userdata-qemu.img")).unwrap(),b"private-symbolic-fixture-preserve");
}
#[test] fn collisions_and_incompatible_profile_block_whole_batch(){
    let (_temp,c)=fixture();fake_sdk(&c);fake_avd(&c,"Profile");
    fake_file(&c.avd_root.join("Incomplete.ini"),b"fixture");
    let plan=plan_managed_avds(&c,&[spec("profile"),spec("Incomplete"),spec("Fresh")]).unwrap();
    assert_eq!(plan.entries[0].action,ManagedAvdAction::BlockedConflict);
    assert_eq!(plan.entries[1].action,ManagedAvdAction::BlockedConflict);
    assert_eq!(plan.entries[2].action,ManagedAvdAction::CreateFresh);
    let cancel=AtomicBool::new(false);
    assert!(provision_managed_avds(&c,&[spec("Incomplete"),spec("Fresh")],&cancel,|_|{}).is_err());
    assert!(!c.avd_root.join("Fresh.avd").exists());
    assert_eq!(fs::read(c.avd_root.join("Incomplete.ini")).unwrap(),b"fixture");
    fake_file(&c.avd_root.join("Profile.ini"),format!("path={}\n",c.avd_root.display()).as_bytes());
    assert_eq!(plan_managed_avds(&c,&[spec("Profile")]).unwrap().entries[0].action,ManagedAvdAction::BlockedConflict);
}
#[test] fn missing_sdk_requires_license_gate_and_package_metadata(){
    let (_temp,c)=fixture();let plan=plan_managed_avds(&c,&[spec("Fresh")]).unwrap();
    assert!(!plan.sdk_ready);assert!(plan.requires_license_review);
    assert!(validate_plan_for_provisioning(&c,&plan).is_err());
    fake_sdk(&c);assert!(verified_managed_sdk(&c));
    fake_file(&managed_image_dir(&c).join("package.xml"),format!("<repository><localPackage path=\"{PLAY_IMAGE}\"/>").as_bytes());
    assert!(!verified_managed_sdk(&c));
    fake_file(&managed_image_dir(&c).join("package.xml"),b"<!DOCTYPE a SYSTEM 'file:///private'><repository><localPackage path='wrong'/></repository>");
    assert!(!verified_managed_sdk(&c));
}

#[test]
fn retry_verifies_packages_before_calling_any_installer() {
    let (_temp, mut c) = fixture();
    assert!(prepare_managed_packages(&c, || panic!("no license consent")).is_err());
    c.review_licenses = true;
    assert!(prepare_managed_packages(&c, || Ok(())).is_err(), "success exit without installed metadata");
    assert!(prepare_managed_packages(&c, || { fake_sdk(&c); Ok(()) }).unwrap());
    // Models a retry after the hardware check failed but before AVD creation.
    assert!(!c.avd_root.join("LAP_Auto.ini").exists());
    assert!(!prepare_managed_packages(&c, || panic!("verified SDK must not reopen licenses or run SDK Manager")).unwrap());
    assert!(!c.avd_root.join("LAP_Auto.ini").exists());
}

#[test]
fn legacy_sdk_repair_never_replaces_verified_image_or_existing_avd(){
    let (_temp,mut c)=fixture();fake_android_packages(&c);fake_avd(&c,"LAP_Auto");
    assert!(verified_managed_android_packages(&c));assert!(!verified_managed_sdk(&c));
    let plan=plan_managed_avds(&c,&[spec("LAP_Auto")]).unwrap();
    assert!(!plan.sdk_ready);assert!(plan.requires_license_review);
    assert!(matches!(plan.entries[0].action,ManagedAvdAction::ReuseExisting(_)));
    assert_eq!(required_managed_packages(&c),[PLATFORM_TOOLS]);
    assert!(prepare_managed_packages(&c,||panic!("license gate must precede repair")).is_err());
    let image=fs::read(managed_image_dir(&c).join("system.img")).unwrap();
    let data=c.avd_root.join("LAP_Auto.avd/userdata-qemu.img");let before=fs::read(&data).unwrap();
    c.review_licenses=true;
    assert!(prepare_managed_packages(&c,||{fake_platform_tools(&c);Ok(())}).unwrap());
    assert!(verified_managed_sdk(&c));assert!(required_managed_packages(&c).is_empty());
    assert_eq!(fs::read(&data).unwrap(),before);assert_eq!(fs::read(managed_image_dir(&c).join("system.img")).unwrap(),image);
    assert!(detect(&c).unwrap().existing_runtime.is_some());
}
