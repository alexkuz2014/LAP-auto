//! Explicitly opted-in test on credential-free, disposable hosted Windows AOSP only.
#![cfg(all(windows,target_arch="x86_64"))]
use lap_core::Control;
use lap_emulator::{EmulatorConfig,ManagedEmulator};
use std::path::PathBuf;
use std::time::{Duration,Instant};
#[test]
#[ignore="hosted Windows only: genuine AOSP boot, private authenticated RPC and owned cleanup"]
fn real_android_guest_ready_frame_and_stop() {
    assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(),Ok("true"));
    assert_eq!(std::env::var("LAP_DISPOSABLE_BOOT_CI").as_deref(),Ok("1"));
    let temp=PathBuf::from(std::env::var_os("RUNNER_TEMP").unwrap()).canonicalize().unwrap();
    let avd=PathBuf::from(std::env::var_os("ANDROID_AVD_HOME").unwrap());
    let resolved=avd.canonicalize().unwrap();assert!(resolved.starts_with(&temp)&&resolved!=temp);
    let meta=std::fs::read_to_string(avd.join("LAP_Smoke.avd/config.ini")).unwrap().replace('\\',"/");
    assert!(meta.lines().any(|l|l.strip_prefix("image.sysdir.1=").is_some_and(|p|p.trim_end_matches('/')=="system-images/android-34/default/x86_64")));
    let sdk=PathBuf::from(std::env::var_os("ANDROID_HOME").unwrap());
    let ctl=ManagedEmulator::new(EmulatorConfig{emulator_path:sdk.join("emulator/emulator.exe"),avd_name:"LAP_Smoke".into(),avd_root:Some(avd),grpc_port:0,headless:true}).unwrap();
    assert!(!ctl.is_owned_running().unwrap());
    let boot=(||->Result<(),String>{
        if ctl.start().is_err() {
            return Err(ctl.startup_diagnostic().map_or_else(||"Unconfirmed start".into(),
                |d|format!("Actual official start failed: {} output={:?} exit={:?}",d.code(),d.output_state(),d.exit_code())));
        }
        assert!(ctl.is_owned_running().unwrap());
        println!("Verified live owned session: unauthenticated probe denied; authenticated status accepted.");
        let end=Instant::now()+Duration::from_secs(240);
        loop {
            let state=ctl.status().map_err(|e|e.message().to_owned())?;
            if state=="ready" {break;}
            if state!="booting"||Instant::now()>=end {return Err("No confirmed Android guest boot.".into())}
            std::thread::sleep(Duration::from_secs(2));
        }
        let frame=ctl.screenshot().map_err(|e|e.message().to_owned())?;
        if frame.width==0||frame.height==0||!frame.png.starts_with(b"\x89PNG\r\n\x1a\n"){return Err("Invalid private guest frame".into())}
        println!("Verified AOSP booted and local PNG {}x{}; no pixels published.",frame.width,frame.height);Ok(())
    })();
    let cleanup=ctl.stop();assert!(!ctl.is_owned_running().unwrap());assert_eq!(ctl.status().unwrap(),"stopped");cleanup.expect("Owned shutdown unconfirmed");
    boot.expect("Full Windows Android acceptance failed");
}
