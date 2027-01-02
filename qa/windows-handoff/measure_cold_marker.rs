//! CI-only: app's actual entry points and controlled AOSP system timeout state.
//! Never accesses a user profile or issues ADB. No Google account or credentials.
use super::*;
use std::io::Cursor;
use std::time::Instant;

fn draw(app:&mut LapApp,ctx:&egui::Context,events:Vec<egui::Event>)->egui::FullOutput{
    ctx.run(egui::RawInput{screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(420.,860.))),events,..Default::default()},|ctx|{app.render(ctx);})
}
fn labels(app:&mut LapApp,ctx:&egui::Context,names:&[&str])->Option<(usize,egui::Pos2)>{
    draw(app,ctx,vec![]).shapes.iter().find_map(|s|match &s.shape{
        egui::Shape::Text(t)=>{
            let pos=t.visual_bounding_rect().center();
            names.iter().position(|name|t.galley.text()==*name).filter(|_|s.clip_rect.contains(pos)).map(|j|(j,pos))
        },_=>None,
    })
}
fn click(app:&mut LapApp,ctx:&egui::Context,names:&[&str]){
    let end=Instant::now()+Duration::from_secs(30);
    let pos=loop{if let Some((_,pos))=labels(app,ctx,names){break pos}
        assert!(Instant::now()<end,"actual expected Home button not found");thread::sleep(Duration::from_millis(200));};
    for pressed in [true,false]{let _=draw(app,ctx,vec![egui::Event::PointerMoved(pos),egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:Default::default()}]);}
}
fn pump(app:&mut LapApp,ctx:&egui::Context){
    let end=Instant::now()+Duration::from_secs(240);
    while app.busy&&Instant::now()<end{let _=draw(app,ctx,vec![]);thread::sleep(Duration::from_millis(200));}
    let _=draw(app,ctx,vec![]);
    assert!(!app.busy,"actual app worker exceeded bounded response deadline");
}
fn wait_ready(ctl:&ManagedEmulator){
    let end=Instant::now()+Duration::from_secs(240);
    loop {let state=ctl.status().expect("authenticated owned guest status failed");
        if state=="ready"{break;} assert!(state=="booting"&&Instant::now()<end,"guest readiness not established");
        thread::sleep(Duration::from_secs(2));
    }
}
#[derive(Clone,Debug)]
struct Word{cx:u32,cy:u32,val:String}
fn words(ctl:&ManagedEmulator)->(Vec<Word>,u32,u32){
    let frame=ctl.screenshot().expect("private authenticated frame missing");
    let (w,h)=(frame.width,frame.height);assert!(w>=240&&h>=300&&w<=3000&&h<=4000);
    let img=image::load_from_memory(&frame.png).unwrap().resize_exact(w*2,h*2,image::imageops::FilterType::Lanczos3);
    let ocr=PathBuf::from(std::env::var_os("LAP_TEST_OCR").unwrap());
    // Absolute binary verified by package digest in CI. OCR local screenshot
    // remains inside this runner, and neither image nor arbitrary text is logged.
    let mut bytes=Cursor::new(Vec::new());img.write_to(&mut bytes,image::ImageFormat::Png).unwrap();
    let file=tempfile::Builder::new().suffix(".png").tempfile().unwrap();
    std::fs::write(file.path(),bytes.into_inner()).unwrap();
    let cmd=std::process::Command::new(&ocr).arg(file.path()).arg("stdout").arg("--tessdata-dir")
        .arg(ocr.parent().unwrap().join("tessdata")).args(["-l","eng","--psm","11","-c","tessedit_create_tsv=1"]).output().unwrap();
    assert!(cmd.status.success(),"test frame OCR failed");
    let mut words=vec![];
    for line in String::from_utf8_lossy(&cmd.stdout).lines(){
        let a:Vec<_>=line.split('\t').collect();
        if a.len()!=12||a[0]!="5"||a[10].parse::<f32>().unwrap_or(-1.)<35.{continue;}
        let (Ok(x),Ok(y),Ok(dx),Ok(dy))=(a[6].parse::<u32>(),a[7].parse::<u32>(),a[8].parse::<u32>(),a[9].parse::<u32>())else{continue;};
        let cx=(x+dx/2)/2;let cy=(y+dy/2)/2;
        if cx>=w||cy>=h{continue;} words.push(Word{cx,cy,val:a[11].to_ascii_lowercase()})
    }
    assert!(!words.iter().any(|s|matches!(s.val.as_str(),"password"|"captcha")),"unexpected non-fixture account UI");
    (words,w,h)
}
fn phrase(seq:&[Word],a:&str,b:Option<&str>)->Option<Word>{
    seq.iter().enumerate().find_map(|(i,x)|(x.val==a&&b.is_none_or(|b|seq.get(i+1).is_some_and(|y|y.val==b&&y.cy.abs_diff(x.cy)<15)))
        .then(||x.clone()))
}
fn contains(seq:&[Word],names:&[&str])->bool{seq.iter().any(|x|names.contains(&x.val.as_str()))}
fn wait_phrase(ctl:&ManagedEmulator,a:&str,b:Option<&str>,context:&[&str],scroll:bool)->Word{
    for i in 0..25 {
        let (v,w,h)=words(ctl);
        if context.is_empty()||contains(&v,context){if let Some(p)=phrase(&v,a,b){return p;}}
        if scroll&&i%4==3 {ctl.swipe(w/2,h*82/100,w/2,h/4,450).unwrap();}
        thread::sleep(Duration::from_secs(1));
    }
    panic!("expected safe guest control not observed: {a}")
}
// Read and change only a harmless Android system setting via the ordinary UI.
// Pixels remain in this disposable runner. No ADB, guest shell or direct files.
fn enter_display(ctl:&ManagedEmulator){
    wait_ready(ctl);
    ctl.key(ControlKey::Home).unwrap();thread::sleep(Duration::from_secs(2));
    let (_,w,h)=words(ctl);
    ctl.swipe(w/2,h*83/100,w/2,h/5,450).unwrap();
    let settings=wait_phrase(ctl,"settings",None,&["search","apps"],true);
    // App drawer labels are under the icons in standard Launcher3. Read back
    // the actual transition; never continue scrolling an unidentified screen.
    ctl.tap(settings.cx,settings.cy.saturating_sub((h/32).max(5))).unwrap();
    let mut list=false;
    for _ in 0..15{let (v,_,_)=words(ctl);if contains(&v,&["settings"])&&contains(&v,&["network","battery","notifications","storage","connected","apps"]){list=true;break;}thread::sleep(Duration::from_secs(1));}
    assert!(list,"Android Settings categories not confirmed after opening from drawer");
    let display=wait_phrase(ctl,"display",None,&["settings","battery","storage","notifications","sound","network","apps","accessibility","wallpaper"],true);
    ctl.tap(display.cx,display.cy).unwrap();thread::sleep(Duration::from_secs(1));
}
fn marker(ctl:&ManagedEmulator,is_reboot:bool){
    enter_display(ctl);
    let timeout=wait_phrase(ctl,"screen",Some("timeout"),&["display","brightness","theme","colors","font"],true);
    if is_reboot{verify_summary(ctl,"10");println!("VERIFIED original 10-minute Display summary on a fresh cold launch.");return;}
    let (v,_,_)=words(ctl);
    assert!(phrase(&v,"10",Some("minutes")).is_none(),"initial display already has chosen marker");
    ctl.tap(timeout.cx,timeout.cy).unwrap();thread::sleep(Duration::from_millis(1000));
    let choice=wait_phrase(ctl,"10",Some("minutes"),&["seconds","minute","minutes","timeout"],true);
    ctl.tap(choice.cx,choice.cy).unwrap();thread::sleep(Duration::from_secs(1));
    let (v,_,_)=words(ctl);
    if phrase(&v,"15",Some("seconds")).is_some()||phrase(&v,"30",Some("seconds")).is_some(){ctl.key(ControlKey::Back).unwrap();thread::sleep(Duration::from_secs(1));}
    let _=wait_phrase(ctl,"screen",Some("timeout"),&["display","theme","font","brightness","colors"],true);
    verify_summary(ctl,"10");
    println!("VERIFIED benign 10-minute timeout on Display summary before GUI stop.");
}
fn verify_summary(ctl:&ManagedEmulator,expected:&str){
    let (v,_,_)=words(ctl);
    assert!(phrase(&v,"screen",Some("timeout")).is_some()&&contains(&v,&["display","theme","font","brightness","colors"]),"not the Settings Display screen");
    assert!(phrase(&v,expected,Some("minutes")).is_some(),"persisted timeout summary not observed");
    assert!(!phrase(&v,"15",Some("seconds")).is_some()&&!phrase(&v,"30",Some("seconds")).is_some(),"option list is not proof of selected timeout");
}
struct WarmGuard<'a>(&'a ManagedEmulator);
impl Drop for WarmGuard<'_> {
    fn drop(&mut self) {
        // Never reinterpret ordinary stop failure as success. The separate
        // warm-up AVD is only a disposable negative control, not the tested
        // subject. On panic, perform the same explicit bounded cleanup.
        let outcome=self.0.stop();
        println!("WARM_FIXTURE_STOP normal={} owned_still_running={:?}",outcome.is_ok(),self.0.is_owned_running());
    }
}
#[test]
#[ignore="explicit disposable Windows AOSP only; real visible-to-headless state preservation"]
fn separate_close_then_cold_marker(){
    assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(),Ok("true"));
    assert_eq!(std::env::var("LAP_DISPOSABLE_BOOT_CI").as_deref(),Ok("1"));
    let avd=PathBuf::from(std::env::var_os("ANDROID_AVD_HOME").unwrap());
    let root=PathBuf::from(std::env::var_os("RUNNER_TEMP").unwrap()).canonicalize().unwrap();
    let dir=avd.canonicalize().unwrap();assert!(dir.starts_with(&root)&&dir!=root);
    let raw=std::fs::read_to_string(avd.join("LAP_Auto.avd/config.ini")).unwrap().replace('\\',"/");
    assert!(raw.lines().any(|l|l.strip_prefix("image.sysdir.1=").is_some_and(|p|p.trim_end_matches('/')=="system-images/android-34/default/x86_64")));
    assert!(raw.lines().any(|l|l.trim()=="fastboot.forceColdBoot=yes")&&raw.lines().any(|l|l.trim()=="fastboot.forceFastBoot=no"));
    let sdk=PathBuf::from(std::env::var_os("ANDROID_HOME").unwrap());
    // Independent throwaway AOSP profile starts first, using exactly the
    // normal product controller and official SDK. No adb commands, helper
    // suppression or changed executable paths. It owns any daemon the SDK
    // elects to create, like an already-open independent Android client.
    let warm_cfg=std::fs::read_to_string(avd.join("LAP_Warm.avd/config.ini")).unwrap().replace('\\',"/");
    assert!(warm_cfg.lines().any(|l|l.strip_prefix("image.sysdir.1=").is_some_and(|p|p.trim_end_matches('/')=="system-images/android-34/default/x86_64")));
    let warm=ManagedEmulator::new(EmulatorConfig{emulator_path:sdk.join("emulator/emulator.exe"),avd_name:"LAP_Warm".to_owned(),avd_root:Some(avd.clone()),grpc_port:0,headless:true}).unwrap();
    warm.start().expect("independent disposable SDK warm-up failed");wait_ready(&warm);
    println!("PRECONDITION independent owned AOSP guest ready without direct adb use.");
    let warm_guard=WarmGuard(&warm);
    let mut app=LapApp::new();let ctx=egui::Context::default();design::configure(&ctx);
    app.accept_provisioned_runtime(ProvisionedRuntime{emulator_path:sdk.join("emulator/emulator.exe"),avd_name:"LAP_Auto".into(),avd_root:Some(avd.clone())},None);
    click(&mut app,&ctx,&["Войти в Google"]);pump(&mut app,&ctx);
    let status=app.incident.summary(app.detail);
    let visible=app.runtime.as_ref().filter(|r|r.ready && !r.settings.headless).map(|r|r.control.clone())
        .unwrap_or_else(||panic!("actual native visible launch failed: {status}"));
    assert_eq!(visible.visible_process_status().unwrap(),VisibleProcessStatus::Running);
    assert!(visible.screenshot().is_err(),"visible sign-in must never expose LAP's control capture channel");
    let script=PathBuf::from(std::env::var_os("GITHUB_WORKSPACE").unwrap()).join("qa/windows-handoff/close-visible-drawer.ps1");
    assert!(script.is_file());
    assert!(std::process::Command::new("powershell.exe").args(["-NonInteractive","-NoProfile","-File"]).arg(&script)
        .env("LAP_SMOKE_TEST_PID",std::process::id().to_string()).status().unwrap().success(),"native AOSP drawer and close fixture not established");
    let end=Instant::now()+Duration::from_secs(100);
    let t0=Instant::now();let mut next=10;

    loop{
        match visible.visible_process_status().unwrap(){
            VisibleProcessStatus::NotRunning|VisibleProcessStatus::Exited{launcher_exit_code:Some(0)}|VisibleProcessStatus::Exited{launcher_exit_code:None}=>break,
            VisibleProcessStatus::Exited{launcher_exit_code:Some(_)}=>panic!("normal close returned explicit nonzero launcher code"),
            VisibleProcessStatus::Running=>{if t0.elapsed().as_secs()>=next{println!("Measured visible Job still active at approx {}s after normal WM_CLOSE",next);next+=10;}assert!(Instant::now()<end,"normal visible window close did not finish the exact measured owned Job");thread::sleep(Duration::from_millis(500));}
        }
    }
    assert!(!visible.is_owned_running().unwrap());
    drop(visible);
    println!("VERIFIED ordinary Android window close and exact owner exit.");
    if std::env::var("LAP_HANDOFF_PHASE").as_deref()==Ok("visible-fixture"){return;}
    for second_boot in [false,true]{
        click(&mut app,&ctx,&["Запустить в фоне",LOGIN_DONE,"Запустить Android снова","Запустить Android"]);pump(&mut app,&ctx);
        let status=app.incident.summary(app.detail);
        let hidden=app.runtime.as_ref().filter(|r|r.ready&&r.settings.headless).map(|r|r.control.clone())
            .unwrap_or_else(||panic!("actual hidden launch is not confirmed: {status}"));
        assert_eq!(warm.status().unwrap(),"ready","peer must remain alive during subject boot");
        let marker_ok=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||marker(&hidden,second_boot))).is_ok();
        if !marker_ok {println!("Marker unavailable: still measuring normal stop, never relaunch without it.");}
        if second_boot && marker_ok {println!("VERIFIED durable setting also survived a separate headless shutdown and cold relaunch.");}
        click(&mut app,&ctx,&["Остановить Android"]);pump(&mut app,&ctx);
        assert!(app.runtime.is_none()&&!hidden.is_owned_running().unwrap(),"app did not verify normal full shutdown; do not relaunch");
        assert_eq!(hidden.status().unwrap(),"stopped");drop(hidden);
        println!("VERIFIED product Home stop completed and owned processes exited.");
        assert!(marker_ok,"clean stop alone is not proof of persistence");
    }
    assert_eq!(warm.status().unwrap(),"ready","the sibling's state must remain untouched by the measured AVD");
    println!("VERIFIED independent AOSP sibling remained alive across measured profile stops.");
    drop(warm_guard);
}
