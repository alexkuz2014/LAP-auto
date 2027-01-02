//! Test-only module appended to the pinned Windows GUI source by the disposable CI job.
//! This is not compiled into shipping binaries. No Google account, credentials, device inputs or ADB.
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
#[ignore="runs only on credential-free, disposable hosted Windows with an actual managed Play AVD"]
fn managed_play_keyboard_ui() {
    assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(),Ok("true"));
    assert_eq!(std::env::var("LAP_DISPOSABLE_BOOT_CI").as_deref(),Ok("1"));
    let local=PathBuf::from(std::env::var_os("LAP_QA_LOCAL").unwrap());
    assert!(local.file_name().unwrap().to_string_lossy().starts_with("lap-test-local-"));
    assert_eq!(std::env::var_os("LOCALAPPDATA").unwrap(),local.as_os_str());
    let c=lap_provision::ProvisionConfig::managed().unwrap();
    let dir=c.avd_root.join("LAP_Auto.avd");
    let file=dir.join("config.ini");
    let before=std::fs::read_to_string(&file).unwrap();
    let target=ProvisionedRuntime{emulator_path:c.sdk_root.join("emulator/emulator.exe"),avd_name:"LAP_Auto".into(),avd_root:Some(c.avd_root.clone())};
    use lap_provision::{managed_keyboard_state,ManagedKeyboardState as K};
    let original=managed_keyboard_state(&target);
    assert!(matches!(original,K::NeedsEnable|K::Enabled),"stock managed profile could not be recognized");
    // All four conditions are independent of any Qt/guest contact. No Play guest is captured or typed into.
    let mut app=LapApp::new();let ctx=egui::Context::default();design::configure(&ctx);
    click_home(&mut app,&ctx,"Настроить Android");pump(&mut app,&ctx);
    assert!(app.setup==SetupState::Ready&&app.avd_name=="LAP_Auto");
    assert_eq!(c.avd_root,app.avd_root.clone().unwrap());
    assert_eq!(std::fs::read_to_string(&file).unwrap(),before,"detection alone mutated profile");
    if original==K::NeedsEnable {
        // Inspection is deliberately non-blocking; wait for its UI result, never synthesize an Event.
        let end=Instant::now()+Duration::from_secs(8);
        loop {
            let frame=ctx.run(egui::RawInput{screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(390.,720.))),..Default::default()},|ctx|{app.render(ctx);});
            let shown=frame.shapes.iter().any(|s|matches!(&s.shape,egui::Shape::Text(t) if t.galley.text()=="Включить клавиатуру и войти"));
            if shown{break} assert!(Instant::now()<end,"consent button not available on real managed disabled keyboard");std::thread::sleep(Duration::from_millis(100));
        }
        click_home(&mut app,&ctx,"Включить клавиатуру и войти");pump(&mut app,&ctx);
        let mut backups=std::fs::read_dir(&dir).unwrap().filter_map(Result::ok)
            .filter(|e|e.file_name().to_string_lossy().starts_with("lap-keyboard-backup-"));
        let backup=backups.next().expect("no backup after explicit repair");
        assert!(backups.next().is_none(),"unexpected multiple changes from one click");
        assert_eq!(std::fs::read_to_string(backup.path().join("config.ini")).unwrap(),before);
        println!("VERIFIED actual stock Play profile needed correction; detect left bytes untouched; explicit UI consent preserved original backup exactly.");
    } else {
        click_home(&mut app,&ctx,"Войти в Google");pump(&mut app,&ctx);
        assert!(std::fs::read_dir(&dir).unwrap().filter_map(Result::ok)
            .all(|e|!e.file_name().to_string_lossy().starts_with("lap-keyboard-backup-")));
        println!("VERIFIED actual stock Play profile already enabled; ordinary login, no repair/backups.");
    }
    assert!(managed_keyboard_state(&target)==K::Enabled,"verified managed keyboard not enabled after launch choice");
    let status=app.incident.summary(app.detail);
    let ctl=app.runtime.as_ref().filter(|r|r.ready).map(|r|r.control.clone())
        .unwrap_or_else(||panic!("actual native visible launch failed: {status}"));
    assert_eq!(ctl.visible_process_status().unwrap(),VisibleProcessStatus::Running);
    let observer = r#"
      $ErrorActionPreference='Stop'
      $end=(Get-Date).AddSeconds(90)
      do {
        $children=@(Get-CimInstance Win32_Process)
        $ids=@([int]$env:LAP_SMOKE_TEST_PID)
        for ($i=0; $i -lt 6; $i++) {
          $ids+=@($children | Where-Object { $ids -contains $_.ParentProcessId -and $ids -notcontains $_.ProcessId } | ForEach-Object ProcessId)
        }
        $sdkRoot=[IO.Path]::GetFullPath((Join-Path $env:ANDROID_HOME 'emulator'))+'\'
        foreach ($child in $children) {
          if (!$child.ExecutablePath -or $ids -notcontains $child.ProcessId -or $child.Name -notin @('emulator.exe','qemu-system-x86_64.exe','qemu-system-x86_64-headless.exe')) {continue}
          if (!([IO.Path]::GetFullPath($child.ExecutablePath).StartsWith($sdkRoot,[StringComparison]::OrdinalIgnoreCase))) {continue}
          $p=Get-Process -Id $child.ProcessId -ErrorAction SilentlyContinue
          if ($p -and $p.MainWindowHandle -ne 0) { exit 0 }
        }
        Start-Sleep -Milliseconds 500
      } while ((Get-Date) -lt $end)
      exit 3
    "#;
    let result=std::process::Command::new("powershell.exe")
       .args(["-NonInteractive","-NoProfile","-Command",observer])
       .env("LAP_SMOKE_TEST_PID",std::process::id().to_string()).status().unwrap();
    assert!(result.success(),"no verified top-level window found on owned SDK process");
    assert_eq!(ctl.visible_process_status().unwrap(),VisibleProcessStatus::Running);
    println!("VERIFIED same managed Play AVD, exact guest process and real visible HWND. No guest readback, password input, account authentication or timing inferred.");
    drop(ctl);drop(app);
}
