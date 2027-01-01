use super::*;
use std::io::Cursor;
use zip::write::SimpleFileOptions;

#[test]
fn pinned_official_download_and_checksum() {
    assert!(TOOLS_URL.starts_with("https://dl.google.com/android/repository/commandlinetools-win-"));
    assert_eq!(TOOLS_SHA256.len(),64);
    assert!(ArchiveKind::Java.url().starts_with("https://corretto.aws/downloads/resources/17.0.21.1.2/"));
    assert_eq!(ArchiveKind::Java.checksum().len(),64);
    assert!(safe_zip_name_for("jdk17.0.21_2/bin/java.exe",ArchiveKind::Java).is_ok());
    assert_eq!(safe_zip_name_for("bin/java.exe",ArchiveKind::Java).unwrap(),Path::new("corretto-rootless/bin/java.exe"));
    assert!(safe_zip_name_for("unrelated.exe",ArchiveKind::Java).is_err());
    assert!(safe_zip_name_for("jdk17.0.21_2/../outside.exe",ArchiveKind::Java).is_err());
    assert!(safe_zip_name_for("cmdline-tools/bin/java.exe",ArchiveKind::Java).is_err());
    assert!(checksum_matches(&sha256_hex(b"abc"),"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
    assert!(!checksum_matches(&sha256_hex(b"abc"),TOOLS_SHA256));
    assert!(!checksum_matches(TOOLS_SHA256,"invalid"));
}
#[test]
fn java_release_versions() {
    assert_eq!(java_major("JAVA_VERSION=\"17.0.13\"\n"),Some(17));
    assert_eq!(java_major("JAVA_VERSION=\"21.0.3+2\"\n"),Some(21));
    assert_eq!(java_major("JAVA_VERSION=\"1.8.0_202\""),Some(8));
    assert_eq!(java_major("JAVA_VERSION=\"bad\"\n"),None);
    assert_eq!(java_major("JAVA_VERSION=17\nJAVA_VERSION=21\n"),None);
}
#[test]
fn zip_path_validation_windows_safe() {
    assert!(safe_zip_name("cmdline-tools/lib/sdkmanager-classpath.jar").is_ok());
    for bad in ["../escape","/cmdline-tools/x","cmdline-tools/../evil","cmdline-tools/a/../../x","cmdline-tools/COM1.txt","cmdline-tools/AUX","cmdline-tools/x:evil","cmdline-tools/a\\b","cmdline-tools/a.","cmdline-tools/./x","cmdline-tools//x","cmdline-tools/evil\0x"] {
        assert!(safe_zip_name(bad).is_err(),"unsafe path accepted");
    }
}
fn fixture(name: &str) -> Cursor<Vec<u8>> {
    let mut zip=zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file(name,SimpleFileOptions::default()).unwrap(); zip.write_all(b"fake sdk fixture").unwrap();
    let mut out=zip.finish().unwrap(); out.set_position(0); out
}
#[test]
fn zip_extraction_and_cancellation() {
    let root=tempfile::tempdir().unwrap();
    let cancel=AtomicBool::new(false);
    extract_verified_archive(fixture("cmdline-tools/bin/sdkmanager.bat"),root.path(), &cancel).unwrap();
    assert_eq!(fs::read(root.path().join("cmdline-tools/bin/sdkmanager.bat")).unwrap(),b"fake sdk fixture");
    assert!(extract_verified_archive(fixture("cmdline-tools/../escape"),root.path(),&cancel).is_err());
    assert!(!root.path().join("escape").exists());
    cancel.store(true,Ordering::Release);
    assert!(extract_verified_archive(fixture("cmdline-tools/bin/new.bat"),root.path(),&cancel).is_err());
    assert!(!root.path().join("cmdline-tools/bin/new.bat").exists());
}
#[test]
fn fake_managed_runtime_detected_without_execution() {
    let temp=tempfile::tempdir().unwrap(); let root=fs::canonicalize(temp.path()).unwrap();
    let sdk=root.join("sdk"); let avd=root.join("avd"); let java=root.join("java");
    let config=ProvisionConfig { sdk_root:sdk.clone(),avd_root:avd.clone(),java_home:Some(java.clone()),review_licenses:false };
    fs::create_dir_all(sdk.join("emulator")).unwrap(); fs::write(sdk.join("emulator").join(exe_name("emulator")),b"not an executable").unwrap();
    fs::create_dir_all(sdk.join("system-images/android-35/google_apis_playstore/x86_64")).unwrap();
    fs::write(sdk.join("system-images/android-35/google_apis_playstore/x86_64/system.img"),b"fake image").unwrap();
    let dir=avd.join("LAP_Auto.avd"); fs::create_dir_all(&dir).unwrap();
    fs::write(avd.join("LAP_Auto.ini"),format!("path={}\n",dir.display())).unwrap();
    fs::write(dir.join("config.ini"),"image.sysdir.1=system-images/android-35/google_apis_playstore/x86_64/\n").unwrap();
    fs::create_dir_all(java.join("bin")).unwrap(); fs::write(java.join("bin").join(exe_name("java")),b"fixture").unwrap(); fs::write(java.join("release"),"JAVA_VERSION=\"21.0.1\"\n").unwrap();
    let missing=detect(&config).unwrap();
    assert!(missing.managed_platform_tools_missing);assert!(missing.existing_runtime.is_none());
    assert!(runtime_at(&sdk,&avd,MANAGED_AVD).is_some());
    fs::create_dir(sdk.join("platform-tools")).unwrap();
    assert!(detect(&config).unwrap().managed_platform_tools_missing);
    fs::write(sdk.join("platform-tools/source.properties"),"Pkg.Revision=37.0.1\n").unwrap();
    let plan=detect(&config).unwrap();
    assert!(!plan.managed_platform_tools_missing);
    assert_eq!(plan.java_home,Some(java)); let runtime=plan.existing_runtime.unwrap();
    assert!(check_runtime_sdk_dependency(&runtime).is_ok());
    assert_eq!(runtime.avd_name,MANAGED_AVD); assert_eq!(runtime.avd_root,Some(avd.clone()));
    assert!(runtime_at(&sdk,&avd,"unrelated").is_none());
    fs::write(avd.join("LAP_Auto.ini"),"path=/not/our/avd\n").unwrap();
    assert!(runtime_at(&sdk,&avd,MANAGED_AVD).is_none());
}

#[test]
fn extractor_rejects_symlink_and_mixed_java_roots() {
    let root=tempfile::tempdir().unwrap();
    let cancel=AtomicBool::new(false);
    let mut zip=zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.add_symlink("cmdline-tools/link","../outside",SimpleFileOptions::default()).unwrap();
    let mut out=zip.finish().unwrap(); out.set_position(0);
    assert!(extract_verified_archive(out,root.path(),&cancel).is_err());
    assert!(!root.path().join("cmdline-tools/link").exists());
    let mut zip=zip::ZipWriter::new(Cursor::new(Vec::new()));
    for name in ["bin/java.exe","jdk17.0.21_2/bin/java.exe"] {
        zip.start_file(name,SimpleFileOptions::default()).unwrap(); zip.write_all(b"fixture").unwrap();
    }
    let mut out=zip.finish().unwrap(); out.set_position(0);
    assert!(extract_archive_kind(out,root.path(),&cancel,ArchiveKind::Java).is_err());
}

#[test]
fn packaged_sdk_repair_preserves_fixture(){assert!(sdk_repair_smoke());}
