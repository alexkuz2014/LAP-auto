//! Single test-only disposable AOSP guest; no SDK account, ADB, guest shell,
//! external data, storage image reading, screenshots on disk, or raw OCR output.
#![cfg(all(target_os="linux",target_arch="x86_64"))]
use lap_core::{Control,ControlKey};
use lap_emulator::{EmulatorConfig,EmulatorResources,ManagedEmulator};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command,Stdio};
use std::time::{Duration,Instant};
const W:u32=1080;
const H:u32=1920;
#[derive(Clone,Debug)]
struct Word { l:u32,t:u32,w:u32,h:u32, text:String }
fn ocr_words(ctl:&ManagedEmulator)->Result<Vec<Word>,String> {
    let f=ctl.screenshot().map_err(|_|"Authenticated frame unavailable")?;
    if (f.width,f.height)!=(W,H) {return Err("Expected exact Pixel 2 1080x1920, not this fixture resolution".into());}
    let mut process=Command::new("/usr/bin/tesseract").args(["stdin","stdout","-l","eng","--psm","11","tsv"])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|_|"Tesseract missing")?;
    process.stdin.take().ok_or("OCR stdin unavailable")?.write_all(&f.png).map_err(|_|"OCR input failed")?;
    let out=process.wait_with_output().map_err(|_|"OCR process failed")?;
    if !out.status.success()||out.stdout.len()>128*1024 {return Err("OCR returned no bounded result".into());}
    let tab=String::from_utf8_lossy(&out.stdout);
    let mut words=vec![];
    for line in tab.lines() {
        let c=line.splitn(12,'\t').collect::<Vec<_>>();
        if c.len()!=12||c[0]!="5"||c[10].parse::<f32>().unwrap_or(-1.)<65. {continue;}
        let (Ok(l),Ok(t),Ok(w),Ok(h))=(c[6].parse::<u32>(),c[7].parse::<u32>(),c[8].parse::<u32>(),c[9].parse::<u32>())else{continue;};
        if w==0 || h==0 || l.saturating_add(w)>W || t.saturating_add(h)>H {continue;}
        words.push(Word{l,t,w,h,text:c[11].trim().to_ascii_lowercase()});
    }
    Ok(words)
}
// A click requires a uniquely recognized English "Airplane mode" label and
// an explicit On/Off nearby in the same narrow column. Unseen state is not Off.
fn airplane(words:&[Word])->Result<(bool,u32,u32),String> {
    let mut found=vec![];
    for a in words.iter().filter(|w|w.text=="airplane") {
        for m in words.iter().filter(|w|w.text=="mode"&&w.t.abs_diff(a.t)<=15&&w.l>=a.l+a.w&&w.l-a.l-a.w<=35) {
            for s in words.iter().filter(|w|matches!(w.text.as_str(),"on"|"off")
                &&w.l.abs_diff(a.l)<=28&&w.t>=a.t+a.h&&w.t-a.t-a.h<=66) {
                found.push((s.text=="on",(a.l+m.l+m.w)/2,a.t+a.h/2));
            }
        }
    }
    if found.len()==1 {Ok(found[0])} else {Err("No unique high-confidence English Airplane mode On/Off in the expected full panel".into())}
}
fn await_ready(ctl:&ManagedEmulator)->Result<(),String> {
    ctl.start().map_err(|_|"Authenticated controller start failed")?;
    let end=Instant::now()+Duration::from_secs(240);
    loop {match ctl.status().as_deref() {
        Ok("ready")=>break, Ok("booting") if Instant::now()<end=>std::thread::sleep(Duration::from_secs(2)), _=>return Err("Guest ready not confirmed".into())
    }}
    std::thread::sleep(Duration::from_secs(4)); Ok(())
}
fn open_panel(ctl:&ManagedEmulator)->Result<(),String> {
    ctl.key(ControlKey::Home).map_err(|_|"Guest Home refused")?;
    std::thread::sleep(Duration::from_secs(1));
    for _ in 0..2 {
        ctl.swipe(W/2,4,W/2,H-160,450).map_err(|_|"Guest shade swipe refused")?;
        std::thread::sleep(Duration::from_millis(900));
    }
    Ok(())
}
fn state(ctl:&ManagedEmulator)->Result<(bool,u32,u32),String> {
    let end=Instant::now()+Duration::from_secs(8);
    loop {
        if let Ok(value)=airplane(&ocr_words(ctl)?) {return Ok(value);}
        if Instant::now()>=end {return Err("Explicit tile On/Off not recognized; no guess/tap".into());}
        std::thread::sleep(Duration::from_millis(500));
    }
}
fn toggle(ctl:&ManagedEmulator,expected_before:bool)->Result<(),String> {
    let (before,x,y)=state(ctl)?;
    if before!=expected_before{return Err("Unexpected baseline; refuse guessed toggle".into());}
    ctl.tap(x,y).map_err(|_|"Verified tile tap refused")?;
    std::thread::sleep(Duration::from_secs(2));
    let (after,_,_)=state(ctl)?;
    if after==before {return Err("Post-tap opposite state was not confirmed".into());}
    Ok(())
}
fn stop(ctl:&ManagedEmulator)->Result<(),String> {
    // Production reports an error on its forceful-kill fallback.
    ctl.stop().map_err(|_|"Graceful shutdown not confirmed")?;
    if ctl.is_owned_running().unwrap_or(true)||ctl.status().as_deref()!=Ok("stopped"){return Err("Owned former session not fully stopped".into());}
    Ok(())
}
#[test]
#[ignore="explicit disposable CI only; alters a single reversible Android guest quick-setting"]
fn persist_aosp_airplane_mode_across_clean_shutdown() {
    assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(),Ok("true"));
    assert_eq!(std::env::var("LAP_DISPOSABLE_GUEST_STATE_CI").as_deref(),Ok("1"));
    let temp=PathBuf::from(std::env::var_os("RUNNER_TEMP").unwrap()).canonicalize().unwrap();
    let avd=PathBuf::from(std::env::var_os("ANDROID_AVD_HOME").unwrap()).canonicalize().unwrap();
    assert!(avd.starts_with(&temp)&&avd!=temp&&avd.join(".lap-disposable-guest-state").is_file());
    let sdk=PathBuf::from(std::env::var_os("ANDROID_HOME").unwrap());
    let config=std::fs::read_to_string(avd.join("LAP_Smoke.avd/config.ini")).unwrap();
    assert!(config.lines().any(|l|l=="fastboot.forceColdBoot=yes")&&config.lines().any(|l|l=="fastboot.forceFastBoot=no"));
    assert!(config.lines().any(|l|l=="hw.lcd.width=1080")&&config.lines().any(|l|l=="hw.lcd.height=1920"));
    let ctl=ManagedEmulator::new_with_resources(EmulatorConfig{emulator_path:sdk.join("emulator/emulator"),avd_name:"LAP_Smoke".into(),avd_root:Some(avd),grpc_port:0,headless:true},EmulatorResources{memory_mb:3072,cpu_cores:2}).unwrap();
    let result=(||->Result<(),String>{
        await_ready(&ctl)?;
        open_panel(&ctl)?;
        let (before,_,_)=state(&ctl)?;
        if before {return Err("Fresh guest did not have independently observed normal Off baseline".into());}
        println!("Baseline: uniquely observed English Airplane mode Off (1080x1920).");
        toggle(&ctl,false)?;
        println!("Negative/positive control: authenticated tap changed explicit Off to On.");
        stop(&ctl)?;
        println!("Ordinary graceful stop returned success; controller stopped and owned process no longer running.");
        await_ready(&ctl)?;
        open_panel(&ctl)?;
        let (after,_,_)=state(&ctl)?;
        if !after {return Err("Persisted On not observed after real cold re-launch".into());}
        println!("After cold re-launch of the same disposable AVD: independently observed English Airplane mode On.");
        toggle(&ctl,true)?;
        println!("Restored guest-only Off state by a confirmed opposite transition.");
        Ok(())
    })();
    let cleanup=stop(&ctl);
    result.expect("Guest persistence not proven");
    cleanup.expect("Final graceful shutdown not confirmed");
    println!("VERIFIED only this AOSP reversible guest setting persisted over confirmed stop/cold-boot.");
}
