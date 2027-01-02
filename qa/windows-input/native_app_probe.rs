//! Test-only module appended to the pinned Windows GUI source by the disposable CI job.
//! Never compiled into shipped binaries. Disposable AOSP field, fixed synthetic letters; no ADB/Google.
use super::*;
use std::time::Instant;

fn pump(app: &mut LapApp, ctx: &egui::Context) {
    let end = Instant::now()+Duration::from_secs(110);
    while app.busy && Instant::now()<end {
        app.drain_events(ctx);
        std::thread::sleep(Duration::from_millis(100));
    }
    app.drain_events(ctx);
    assert!(!app.busy, "GUI worker did not report within deadline");
}
fn click_home(app: &mut LapApp, ctx: &egui::Context, label: &str) {
    let mut draw = |events| ctx.run(egui::RawInput{
        screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(390.,720.))),
        events, ..Default::default()
    }, |ctx| {app.render(ctx);});
    let page=draw(vec![]);
    let pos=page.shapes.iter().find_map(|s| match &s.shape {
        egui::Shape::Text(t) if t.galley.text()==label => {
            let p=t.visual_bounding_rect().center();
            s.clip_rect.contains(p).then_some(p)
        }
        _=>None,
    }).expect("actual user button missing");
    for pressed in [true,false] {
        let _ = draw(vec![egui::Event::PointerMoved(pos),egui::Event::PointerButton {
            pos,button:egui::PointerButton::Primary,pressed,modifiers:Default::default()
        }]);
    }
}
#[test]
#[ignore = "only on explicitly opted-in, disposable Windows runner with credential-free AOSP AVD"]
fn windows_hosted_real_app_launch() {
    assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(),Ok("true"));
    assert_eq!(std::env::var("LAP_DISPOSABLE_BOOT_CI").as_deref(),Ok("1"));
    let name="LAP_Auto";
    let avd=PathBuf::from(std::env::var_os("ANDROID_AVD_HOME").unwrap());
    let temp=PathBuf::from(std::env::var_os("RUNNER_TEMP").unwrap()).canonicalize().unwrap();
    let canonical=avd.canonicalize().unwrap();
    assert!(canonical.starts_with(&temp) && canonical != temp && avd.join("LAP_Auto.avd/config.ini").is_file());
    let sdk=PathBuf::from(std::env::var_os("ANDROID_HOME").unwrap());
    let exe=sdk.join("emulator/emulator.exe");
    let mode=std::env::var("LAP_SMOKE_MODE").unwrap();
    assert_eq!(mode,"visible");
    let mut app=LapApp::new();
    let ctx=egui::Context::default();
    design::configure(&ctx);
    // Single explicit selection: a public AOSP-only image, not the Play account workflow.
    // AOSP contains no Google account UI. Keep the product launch path, not its Play package detector.
    app.accept_provisioned_runtime(ProvisionedRuntime{
        emulator_path:exe, avd_name:name.into(), avd_root:Some(avd)
    });
    click_home(&mut app,&ctx,"Войти в Google");
    assert!(app.busy);
    pump(&mut app,&ctx);
    let status=app.incident.summary(app.detail);
    let ctl=app.runtime.as_ref().filter(|r| r.ready).map(|r|r.control.clone())
        .unwrap_or_else(||panic!("actual Home visible launch failed: {status}"));
    assert!(ctl.is_owned_running().unwrap());
    assert_eq!(ctl.visible_process_status().unwrap(),VisibleProcessStatus::Running);
    let driver=PathBuf::from(std::env::var_os("GITHUB_WORKSPACE").unwrap())
        .join("qa/windows-input/visible-probe.ps1");
    assert!(driver.is_file());
    let result=std::process::Command::new("powershell.exe")
        .args(["-NonInteractive","-NoProfile","-File"]).arg(&driver)
        .env("LAP_SMOKE_TEST_PID",std::process::id().to_string()).status().unwrap();
    // Drop the exact owned session on every result including inconclusive host/negative control.
    drop(ctl);
    drop(app);
    assert!(result.success(),"native visible keyboard proof did not complete (check typed stage, not Google auth).");
}
