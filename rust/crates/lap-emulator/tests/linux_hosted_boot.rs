//! Opt-in hosted-runner check against the official, credential-free AOSP AVD.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use lap_core::Control;
use lap_emulator::{EmulatorConfig, EmulatorResources, ManagedEmulator};
use std::path::PathBuf;
use std::time::{Duration, Instant};

// Independent of the Rust controller's own status bit. Record the PID/birth
// of the official worker from this disposable invocation's private directory.
// Do not read or print registration values, credentials, pixels, or host paths.
fn process_birth(pid:u32) -> std::io::Result<u64> {
    let stat=std::fs::read_to_string(format!("/proc/{pid}/stat"))?;
    let bad=|| std::io::Error::other("Unrecognized owned worker metadata.");
    let (_,fields)=stat.rsplit_once(") ").ok_or_else(bad)?;
    fields.split_ascii_whitespace().nth(19).and_then(|v|v.parse().ok()).ok_or_else(bad)
}
fn observed_guest(temp:&std::path::Path) -> Result<(u32,u64),String> {
    let root=std::env::temp_dir().canonicalize().map_err(|_|"Missing test temp root.")?;
    if root==temp || !root.starts_with(temp){return Err("Use a new private TMPDIR under RUNNER_TEMP for this smoke.".into());}
    let mut guest=None;
    for entry in std::fs::read_dir(root).map_err(|_|"Missing test temp root.")? {
        let entry=entry.map_err(|_|"Private root entry unavailable.")?;
        if !entry.file_name().to_string_lossy().starts_with("lap-emulator-") || !entry.file_type().is_ok_and(|t|t.is_dir()){continue;}
        let dir=entry.path().join("avd/running");
        let files=std::fs::read_dir(dir).map_err(|_|"Private SDK registration unavailable.")?;
        for entry in files {
            let entry=entry.map_err(|_|"Private registration entry unavailable.")?;
            let n=entry.file_name();let n=n.to_string_lossy();
            let Some(id)=n.strip_prefix("pid_").and_then(|s|s.strip_suffix(".ini")) else {continue;};
            let Some(pid)=id.strip_suffix("_info").unwrap_or(id).parse::<u32>().ok().filter(|n|*n>0) else {continue;};
            let birth=process_birth(pid).map_err(|_|"Private registered worker could not be witnessed.")?;
            if guest.replace((pid,birth)).is_some(){return Err("Disposal check requires exactly one worker.".into());}
        }
    }
    guest.ok_or_else(||"Private registered worker was not found.".into())
}
#[test]
#[ignore = "requires a disposable AOSP AVD on an explicitly enabled KVM runner"]
fn official_aosp_guest_ready_and_owned_cleanup() {
    assert_eq!(std::env::var("LAP_DISPOSABLE_BOOT_CI").as_deref(), Ok("1"));
    let temp = PathBuf::from(std::env::var_os("RUNNER_TEMP").expect("runner temp")).canonicalize().unwrap();
    let avd_root = PathBuf::from(std::env::var_os("ANDROID_AVD_HOME").expect("private AVD home")).canonicalize().unwrap();
    assert!(avd_root.starts_with(&temp) && avd_root != temp);
    let emulator = PathBuf::from(std::env::var_os("ANDROID_HOME").expect("SDK")).join("emulator/emulator");
    let controller = ManagedEmulator::new_with_resources(EmulatorConfig {
        emulator_path: emulator, avd_name: "LAP_Smoke".into(), avd_root: Some(avd_root),
        grpc_port: 0, headless: true,
    }, EmulatorResources { memory_mb: 3072, cpu_cores: 2 }).unwrap();
    // Construction has not launched/attached to a process.
    assert_eq!(controller.status().unwrap(), "stopped");
    assert!(!controller.is_owned_running().unwrap());
    // Start requires private registration, a denied unauthenticated RPC and a
    // successful authenticated local RPC before publishing the session.
    let mut witness = None;
    let boot = (|| -> Result<(), String> {
        controller.start().map_err(|e| e.message().to_owned())?;
        witness=Some(observed_guest(&temp)?);
        println!("Private authenticated controller started; guest ready not yet established.");
        let deadline = Instant::now() + Duration::from_secs(240);
        loop {
            let status = controller.status().map_err(|e| e.message().to_owned())?;
            match status.as_str() {
                "ready" => break,
                "booting" if Instant::now() < deadline => std::thread::sleep(Duration::from_secs(2)),
                "booting" => return Err("Guest boot deadline elapsed.".into()),
                _ => return Err("Guest process stopped before readiness.".into()),
            }
        }
        let frame = controller.screenshot().map_err(|e| e.message().to_owned())?;
        assert!(frame.width > 0 && frame.height > 0);
        // Pixels remain in process memory; no screenshots, tokens, credentials,
        // AVD data, device input, Google Play or game installation in the report.
        println!("Authenticated guest booted; validated local PNG dimensions {}x{}.", frame.width, frame.height);
        Ok(())
    })();
    let cleanup = controller.stop();
    assert!(!controller.is_owned_running().unwrap(), "Owned process still running.");
    assert_eq!(controller.status().unwrap(), "stopped");
    cleanup.expect("Owned graceful shutdown could not be confirmed");
    println!("Owned process stopped and controller retired.");
    boot.expect("Authenticated headless AOSP boot/screenshot failed");
    let (pid,birth)=witness.expect("Boot requires an independently witnessed worker.");
    let deadline=Instant::now()+Duration::from_secs(8);
    loop {
        match process_birth(pid) {
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>break,
            Ok(other) if other!=birth=>break, // numeric PID reused; original exited
            Ok(_) if Instant::now()<deadline=>std::thread::sleep(Duration::from_millis(100)),
            _=>panic!("Original SDK worker disappearance was not independently confirmed."),
        }
    }
    println!("Independently confirmed the registered SDK worker exited.");
}
