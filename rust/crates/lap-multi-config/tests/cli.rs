use std::{fs, process::Command};

#[test]
fn actual_checker_uses_only_fixture_metadata_and_sanitizes_errors() {
    let t = tempfile::tempdir().unwrap();
    let parent = fs::canonicalize(t.path()).unwrap();
    let mut instances = Vec::new();
    for i in 1..=2 {
        let name = format!("Profile_{i}");
        let root = parent.join(format!("{name}.avd"));
        fs::create_dir(&root).unwrap();
        fs::write(parent.join(format!("{name}.ini")), format!("path={}\n", root.display())).unwrap();
        fs::write(root.join("config.ini"), "fixture=metadata\n").unwrap();
        fs::write(root.join("userdata-qemu.img"), b"untouched-fixture").unwrap();
        instances.push(serde_json::json!({"id":format!("p{i}"),"avd_name":name,"writable_avd_dir":root,"memory_mb":3072,"cpu_cores":2}));
    }
    let cfg = parent.join("multi.json");
    let value = serde_json::json!({"version":1,"budget":{"ram_mib":8192,"cpu_millicores":5000},"instances":instances});
    fs::write(&cfg,serde_json::to_vec(&value).unwrap()).unwrap();
    let run = |args:&[&str]| { let mut c=Command::new(env!("CARGO_BIN_EXE_lap-multi-check")); c.arg("--check-multi").arg(&cfg).args(args).env_remove("BOT_TOKEN"); c.output().unwrap() };
    let good = run(&["--host-ram-mib","16384","--host-logical-cores","8","--host-free-disk-gib","100","--json"]);
    assert!(good.status.success(),"{}",String::from_utf8_lossy(&good.stderr));
    let output:serde_json::Value=serde_json::from_slice(&good.stdout).unwrap();
    assert_eq!(output["instance_count"],2);
    assert_eq!(output["requested_guest_ram_mib"],6144);
    assert_eq!(run(&["--host-ram-mib","4096"]).status.code(),Some(3));
    let mut bad = value;
    bad["bot_token"] = serde_json::json!("MOCK_PRIVATE_TOKEN");
    fs::write(&cfg,serde_json::to_vec(&bad).unwrap()).unwrap();
    let invalid=run(&[]);assert_eq!(invalid.status.code(),Some(2));
    assert!(!String::from_utf8_lossy(&invalid.stderr).contains("MOCK_PRIVATE_TOKEN"));
    assert_eq!(fs::read(parent.join("Profile_1.avd/userdata-qemu.img")).unwrap(),b"untouched-fixture");
}
