use std::process::Command;

fn cli() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lap-auto-linux"));
    command.env_clear();
    command
}

#[test]
fn help_and_offline_check_need_no_token_or_device() {
    let help = cli().arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("--check-config"));
    let check = cli().args(["--check-config", "--emulator-path", "/does/not/exist"]).output().unwrap();
    assert!(check.status.success());
    assert!(String::from_utf8_lossy(&check.stdout).contains("OK:"));
    let bad = cli().args(["--check-config", "--grpc-port", "65600"]).output().unwrap();
    assert!(!bad.status.success());
    assert!(!cli().args(["--check-config", "--start"]).status().unwrap().success());
}

#[test]
fn visible_login_is_separate_and_needs_no_telegram_credentials() {
    // A nonexistent executable is rejected before Android can run. This must
    // reach the local session branch rather than fail on missing bot credentials.
    let missing = cli().args(["--visible", "--avd-name", "Test_AVD", "--emulator-path", "/does/not/exist"]).output().unwrap();
    assert_eq!(missing.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&missing.stdout).contains("Telegram отключён"));
    assert!(!String::from_utf8_lossy(&missing.stderr).contains("BOT_TOKEN"));
    let ignored = cli().env("BOT_TOKEN", "INVALID-SECRET").env("ALLOWED_USER_IDS", "invalid")
        .args(["--check-config", "--visible", "--avd-name", "Test_AVD"]).output().unwrap();
    assert!(ignored.status.success());
    assert!(!String::from_utf8_lossy(&ignored.stdout).contains("INVALID-SECRET"));
    assert!(!String::from_utf8_lossy(&ignored.stderr).contains("INVALID-SECRET"));
    assert_eq!(cli().arg("--visible").output().unwrap().status.code(), Some(2));
    assert_eq!(cli().args(["--visible", "--start"]).output().unwrap().status.code(), Some(2));
    assert_eq!(cli().args(["--visible", "--allowed-user-ids", "5"]).output().unwrap().status.code(), Some(2));
}

#[test]
fn rejects_token_argument_without_echoing_it() {
    let output = cli().arg("--token=DO-NOT-LEAK-THIS").output().unwrap();
    assert!(!output.status.success());
    assert!(!String::from_utf8_lossy(&output.stdout).contains("DO-NOT-LEAK-THIS"));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("DO-NOT-LEAK-THIS"));
}

#[cfg(unix)]
#[test]
fn explicitly_selected_config_must_be_owner_only() {
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::time::{SystemTime, UNIX_EPOCH};
    let filename = format!("lap-auto-cli-test-{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos());
    let path = std::env::temp_dir().join(filename);
    let mut file = OpenOptions::new().create_new(true).write(true).mode(0o600).open(&path).unwrap();
    write!(file, "BOT_TOKEN=1234:FAKE-TEST-TOKEN\nALLOWED_USER_IDS=5,9\nAVD_NAME=Test_AVD\n").unwrap();
    drop(file);
    let secure = cli().args(["--check-config", "--config"]).arg(&path).output().unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    let insecure = cli().args(["--check-config", "--config"]).arg(&path).output().unwrap();
    fs::remove_file(&path).unwrap();
    assert!(secure.status.success());
    assert!(!insecure.status.success());
    for output in [secure, insecure] {
        assert!(!String::from_utf8_lossy(&output.stdout).contains("FAKE-TEST-TOKEN"));
        assert!(!String::from_utf8_lossy(&output.stderr).contains("FAKE-TEST-TOKEN"));
    }
}
