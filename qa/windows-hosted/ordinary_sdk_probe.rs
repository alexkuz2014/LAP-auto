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
#[ignore = "only on explicitly opted-in, disposable Windows runner with credential-free AOSP AVD"]
fn windows_hosted_real_app_launch() {
    assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(),Ok("true"));
    assert_eq!(std::env::var("LAP_DISPOSABLE_BOOT_CI").as_deref(),Ok("1"));
    let name="LAP_Smoke";
    let avd=PathBuf::from(std::env::var_os("ANDROID_AVD_HOME").unwrap());
    let temp=PathBuf::from(std::env::var_os("RUNNER_TEMP").unwrap()).canonicalize().unwrap();
    let canonical=avd.canonicalize().unwrap();
    assert!(canonical.starts_with(&temp) && canonical != temp && avd.join("LAP_Smoke.avd/config.ini").is_file());
    let sdk=PathBuf::from(std::env::var_os("ANDROID_HOME").unwrap());
    let exe=sdk.join("emulator/emulator.exe");
    let mode=std::env::var("LAP_SMOKE_MODE").unwrap();
    assert!(mode=="visible" || mode=="headless");
    let mut app=LapApp::new();
    let ctx=egui::Context::default();
    design::configure(&ctx);
    // Single explicit selection: a public AOSP-only image, not the Play account workflow.
    if std::env::var("LAP_EXACT_PLAY_CI").as_deref()==Ok("1") {
        assert_eq!(mode,"visible"); // Never inspect or enter an account, record a screen, or send device input.
        click_home(&mut app,&ctx,"Настроить Android");
        pump(&mut app,&ctx);
        assert!(app.setup==SetupState::Ready && app.avd_name==name,
            "actual setup did not recognize the unique official clean Play AVD");
        assert_eq!(PathBuf::from(&app.emulator_path).canonicalize().unwrap(),exe.canonicalize().unwrap());
        println!("VERIFIED actual Home setup detected disposable official Play API 35 AVD.");
    } else {
        app.accept_provisioned_runtime(ProvisionedRuntime{
            emulator_path:exe, avd_name:name.into(), avd_root:Some(avd)
        });
    }
    if mode=="visible" { click_home(&mut app,&ctx,"Войти в Google"); }
    else { app.request_launch(true); }
    assert!(app.busy);
    pump(&mut app,&ctx);
    let status=app.incident.summary(app.detail);
    let ctl=app.runtime.as_ref().filter(|r| r.ready).map(|r|r.control.clone())
        .unwrap_or_else(||panic!("LAP actual {mode} AOSP launch failed: {status}"));
    assert!(ctl.is_owned_running().unwrap());
    if mode=="headless" {
        let end=Instant::now()+Duration::from_secs(240);
        loop {
            let status=ctl.status().expect("authenticated status RPC failed");
            if status=="ready" {break;}
            assert!(status=="booting" && Instant::now()<end,"official AOSP guest never reached verified ready");
            std::thread::sleep(Duration::from_secs(2));
        }
        let frame=ctl.screenshot().expect("local authenticated frame unavailable");
        assert!(frame.width>0 && frame.height>0 && frame.png.starts_with(b"\x89PNG\r\n\x1a\n"));
        println!("VERIFIED headless: authenticated AOSP ready and local PNG {}x{}; pixels not logged.",frame.width,frame.height);
        app.request_stop_all();pump(&mut app,&ctx);
        assert!(app.runtime.is_none()&&!ctl.is_owned_running().unwrap());
        println!("VERIFIED headless: owned process stopped.");
    } else {
        assert_eq!(ctl.visible_process_status().unwrap(),VisibleProcessStatus::Running);
        // Look only at guest subprocesses descended from THIS test process and within THIS SDK.
        // Never interact with unrelated windows or any accounts. Observe an actual top-level HWND.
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
        println!("VERIFIED visible: actual home button, official owned emulator process and native window, no sign-in attempted or inferred.");
    }
    drop(ctl);
    drop(app);
}
