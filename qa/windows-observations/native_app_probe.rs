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
fn draw(app:&mut LapApp,ctx:&egui::Context,events:Vec<egui::Event>)->egui::FullOutput{
    ctx.run(egui::RawInput{screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(420.,1100.))),events,..Default::default()},|ctx|{app.render(ctx);})
}
fn text_at(out:&egui::FullOutput,label:&str)->Option<egui::Pos2>{
    out.shapes.iter().find_map(|s|match &s.shape{
        egui::Shape::Text(t) if t.galley.text()==label=>{let p=t.visual_bounding_rect().center();s.clip_rect.contains(p).then_some(p)},
        _=>None,
    })
}
fn click_home(app:&mut LapApp,ctx:&egui::Context,label:&str)->Vec<String>{
    let pos=text_at(&draw(app,ctx,vec![]),label).expect("actual user button missing");
    let mut copied=vec![];
    for pressed in [true,false]{for cmd in draw(app,ctx,vec![egui::Event::PointerMoved(pos),egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:Default::default()}]).platform_output.commands{
        if let egui::OutputCommand::CopyText(s)=cmd{copied.push(s);}
    }}
    copied
}
fn owned_window(shall_close:bool){
    let observer=r#"
      $ErrorActionPreference='Stop'
      Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class OwnWindowClose {
 [DllImport("user32.dll",SetLastError=true)] public static extern bool PostMessage(IntPtr h,uint msg,IntPtr wp,IntPtr lp);
 [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h,out uint id);
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
}
'@
      $end=(Get-Date).AddSeconds(90)
      do {
        $children=@(Get-CimInstance Win32_Process)
        $ids=@([int]$env:LAP_SMOKE_TEST_PID)
        for ($i=0; $i -lt 6; $i++) {
          $ids+=@($children | Where-Object { $ids -contains $_.ParentProcessId -and $ids -notcontains $_.ProcessId } | ForEach-Object ProcessId)
        }
        $sdkRoot=[IO.Path]::GetFullPath((Join-Path $env:ANDROID_HOME 'emulator'))+'\'
        foreach ($child in $children) {
          if (!$child.ExecutablePath -or $ids -notcontains $child.ProcessId -or $child.Name -notin @('emulator.exe','qemu-system-x86_64.exe')) {continue}
          if (!([IO.Path]::GetFullPath($child.ExecutablePath).StartsWith($sdkRoot,[StringComparison]::OrdinalIgnoreCase))) {continue}
          $p=Get-Process -Id $child.ProcessId -ErrorAction SilentlyContinue
          if (!$p -or $p.MainWindowHandle -eq 0) {continue}
          $win=$p.MainWindowHandle
          $actual=[uint32]0
          if([OwnWindowClose]::GetWindowThreadProcessId($win,[ref]$actual) -eq 0 -or $actual -ne $p.Id -or ![OwnWindowClose]::IsWindowVisible($win)){continue}
          if($env:LAP_QA_CLOSE -eq 'yes'){
            if(![OwnWindowClose]::PostMessage($win,0x10,[IntPtr]::Zero,[IntPtr]::Zero)){throw 'Ordinary native window close did not post'}
          }
          exit 0
        }
        Start-Sleep -Milliseconds 500
      } while ((Get-Date) -lt $end)
      exit 3
    "#;
    let result=std::process::Command::new("powershell.exe").args(["-NonInteractive","-NoProfile","-Command",observer])
        .env("LAP_SMOKE_TEST_PID",std::process::id().to_string()).env("LAP_QA_CLOSE",if shall_close{"yes"}else{"no"}).status().unwrap();
    assert!(result.success(),"no verified top-level window found on owned SDK process");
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
    let ctx=egui::Context::default();design::configure(&ctx);ctx.style_mut(|s|s.animation_time=0.);
    let mut app=LapApp::with_dev_log(Some(DevLog::open().expect("native private dev log unavailable")),Some(ctx.clone()));
    click_home(&mut app,&ctx,"Настроить Android");pump(&mut app,&ctx);
    assert!(app.setup==SetupState::Ready&&app.avd_name=="LAP_Auto");
    assert_eq!(c.avd_root,app.avd_root.clone().unwrap());
    assert_eq!(std::fs::read_to_string(&file).unwrap(),before,"detection alone mutated profile");
    if original==K::NeedsEnable {
        // Inspection is deliberately non-blocking; wait for its UI result, never synthesize an Event.
        let end=Instant::now()+Duration::from_secs(8);
        loop {
            let frame=ctx.run(egui::RawInput{screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(420.,1100.))),..Default::default()},|ctx|{app.render(ctx);});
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
    owned_window(false);
    assert_eq!(ctl.visible_process_status().unwrap(),VisibleProcessStatus::Running);
    assert!(ctl.screenshot().is_err(),"visible sign-in must never support capture through LAP");
    let end=Instant::now()+Duration::from_secs(90);
    let notice="SDK сообщает о программной графике";
    loop {
        if text_at(&draw(&mut app,&ctx,vec![]),notice).is_some(){break}
        if Instant::now()>=end{panic!("No positive SDK adapter marker surfaced from actual runner; no hardware conclusion")}
        // This is the actual manual user command; no synthetic worker Events.
        if text_at(&draw(&mut app,&ctx,vec![]),"Проверить состояние Android").is_some(){
            click_home(&mut app,&ctx,"Проверить состояние Android");
        }
        thread::sleep(Duration::from_secs(1));
    }
    assert_eq!(ctl.visible_graphics_observation(),VisibleGraphicsObservation::SoftwareAdapterReported);
    assert_eq!(app.privacy.mode(),LOGIN);
    let folder=app.dev.lock().unwrap().as_ref().unwrap().folder().to_owned();
    let mut typed_positive=0;
    for row in std::fs::read_dir(folder).unwrap().filter_map(Result::ok){
        if row.path().extension().is_some_and(|s|s=="log"){
            let text=std::fs::read_to_string(row.path()).unwrap();
            assert!(!text.contains("SwiftShader")&&!text.contains("Graphics Adapter"));
            typed_positive+=text.matches("event=VisibleGraphicsObserved class=SoftwareAdapterReported exit=-").count();
        }
    }
    assert_eq!(typed_positive,1,"typed SDK adapter result missing or duplicated");
    println!("VERIFIED actual SDK software adapter observation reached the Home label and one typed private diagnostic; raw adapter string was absent.");
    click_home(&mut app,&ctx,"Окно тормозит или не печатает?");
    click_home(&mut app,&ctx,"Замер нагрузки ПК");
    let end=Instant::now()+Duration::from_secs(8);
    while text_at(&draw(&mut app,&ctx,vec![]),"Копировать замер").is_none(){assert!(Instant::now()<end,"host measurement didn't finish");thread::sleep(Duration::from_millis(100));}
    let copied=click_home(&mut app,&ctx,"Копировать замер");assert_eq!(copied.len(),1);
    let lines:Vec<_>=copied[0].lines().collect();assert_eq!(lines.len(),4);assert_eq!(lines[0],"LAP host snapshot v1");
    let cpu=lines[1].strip_prefix("CPU_TOTAL_PERCENT=").unwrap();assert!(cpu=="unavailable"||cpu.parse::<u8>().is_ok_and(|v|v<=100));
    let total=lines[2].strip_prefix("PHYSICAL_RAM_TOTAL_MIB=").unwrap().parse::<u64>().expect("native RAM total missing");
    let available=lines[3].strip_prefix("PHYSICAL_RAM_AVAILABLE_MIB=").unwrap().parse::<u64>().expect("native RAM available missing");
    assert!(total>0&&available<=total);
    assert_eq!(app.privacy.mode(),LOGIN);assert_eq!(ctl.visible_process_status().unwrap(),VisibleProcessStatus::Running);
    println!("VERIFIED user-opt-in native host load result and exactly four-line numerical clipboard summary; Android stayed open.");
    owned_window(true);
    let end=Instant::now()+Duration::from_secs(150);
    loop {
        if text_at(&draw(&mut app,&ctx,vec![]),"Прошлый запуск: программная графика").is_some(){break;}
        if Instant::now()>=end{panic!("Ordinary visible close/last-launch label not confirmed");}
        thread::sleep(Duration::from_secs(1));
    }
    assert!(!ctl.is_owned_running().unwrap());assert_eq!(app.privacy.mode(),IDLE);
    assert_eq!(app.runtime.is_none(),true);
    println!("VERIFIED normal owned visible window close; old observation explicitly labeled as past, not current.");
    drop(ctl);drop(app);
}
