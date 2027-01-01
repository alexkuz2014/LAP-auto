//! Opt-in hosted-runner check against the official, credential-free AOSP AVD.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use lap_core::Control;
use lap_emulator::{EmulatorConfig, EmulatorResources, ManagedEmulator};
use std::path::PathBuf;
use std::time::{Duration, Instant};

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
    let boot = (|| -> Result<(), String> {
        controller.start().map_err(|e| e.message().to_owned())?;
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
}
