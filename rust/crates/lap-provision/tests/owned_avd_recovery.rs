//! Exercise the public discovery entry point. Environment changes are scoped
//! to a child process so parallel tests and real SDKs are never touched.
use lap_provision::{detect, ProvisionConfig, MANAGED_AVD};
use std::{fs, path::Path, process::Command};

fn write(path: &Path, contents: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

const IMAGE: &str = "system-images/android-35/google_apis_playstore/x86_64";
fn runtime_fixture(sdk: &Path, avd: &Path, name: &str) {
    let binary = if cfg!(windows) { "emulator.exe" } else { "emulator" };
    write(&sdk.join("emulator").join(binary), b"inert fixture");
    write(&sdk.join(IMAGE).join("system.img"), b"fixture");
    write(&sdk.join("platform-tools/source.properties"), b"Pkg.Revision=37.0.1\n");
    let profile = avd.join(format!("{name}.avd"));
    write(&profile.join("config.ini"), format!("image.sysdir.1={IMAGE}/\n").as_bytes());
    write(&avd.join(format!("{name}.ini")), format!("path={}\n", profile.display()).as_bytes());
}

#[test]
fn discovery_never_switches_away_from_a_damaged_owned_profile() {
    let tmp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap().join("Профиль LAP");
    let ext = root.join("external");
    runtime_fixture(&ext.join("sdk"), &ext.join("avd"), "ExternalFixture");
    let isolated = root.join("unused");
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "isolated_discovery", "--nocapture"])
        .env("LAP_TEST_OWNED_AVD_CHILD", "1")
        .env("ANDROID_HOME", ext.join("sdk")).env("ANDROID_SDK_ROOT", ext.join("sdk"))
        .env("ANDROID_AVD_HOME", ext.join("avd")).env("ANDROID_USER_HOME", &isolated)
        .env("ANDROID_EMULATOR_HOME", &isolated).env("USERPROFILE", &isolated)
        .env("HOME", &isolated).env("LOCALAPPDATA", &isolated)
        .status().unwrap();
    assert!(status.success());
}

#[test]
fn isolated_discovery() {
    if std::env::var_os("LAP_TEST_OWNED_AVD_CHILD").is_none() { return; }
    let tmp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap().join("Мой профиль");
    let c = ProvisionConfig { sdk_root: root.join("sdk"), avd_root: root.join("avd"), java_home: None, review_licenses: false };
    let selected = || detect(&c).unwrap().existing_runtime.map(|r| r.avd_name);
    assert_eq!(selected().as_deref(), Some("ExternalFixture"), "fresh setup: external fixture must actually be discoverable");

    let data = c.avd_root.join("LAP_Auto.avd/userdata-qemu.img");
    write(&data, b"preserve-this-account");
    assert!(detect(&c).unwrap_err().to_string().contains("регистрац"), "profile directory only: must stop before setup");

    runtime_fixture(&c.sdk_root, &c.avd_root, MANAGED_AVD);
    assert_eq!(selected().as_deref(), Some(MANAGED_AVD));
    let image = c.sdk_root.join(IMAGE).join("system.img");
    fs::remove_file(&image).unwrap();
    assert_eq!(selected(), None, "missing SDK image: must not substitute external account");
    assert!(detect(&c).unwrap().managed_runtime_needs_repair);
    write(&image, b"restored fixture image");
    assert_eq!(selected().as_deref(), Some(MANAGED_AVD));
    let emulator = c.sdk_root.join("emulator").join(if cfg!(windows) { "emulator.exe" } else { "emulator" });
    fs::remove_file(&emulator).unwrap();
    assert!(detect(&c).unwrap().managed_runtime_needs_repair);
    assert_eq!(selected(), None);
    write(&emulator, b"restored fixture emulator");
    let config_file = c.avd_root.join("LAP_Auto.avd/config.ini");
    let original_config = fs::read(&config_file).unwrap();
    write(&config_file, b"image.sysdir.1=system-images/android-34/google_apis_playstore/x86_64/\n");
    assert!(detect(&c).unwrap_err().to_string().contains("другой версии"));
    assert_eq!(fs::read(&data).unwrap(), b"preserve-this-account");
    write(&config_file, &original_config);
    assert_eq!(selected().as_deref(), Some(MANAGED_AVD));
    // A surviving registration without its data directory is also a claim.
    fs::rename(c.avd_root.join("LAP_Auto.avd"), c.avd_root.join("preserved.avd")).unwrap();
    assert!(detect(&c).unwrap_err().to_string().contains("регистрац"), "registration only: must stop before setup");
    assert!(lap_provision::provision(&c, &std::sync::atomic::AtomicBool::new(false), |event| {
        assert_eq!(event.stage, "detect", "incomplete registration must stop before install or licenses");
    }).is_err());
    assert_eq!(fs::read(c.avd_root.join("preserved.avd/userdata-qemu.img")).unwrap(), b"preserve-this-account");
}
