use super::*;

fn fixture() -> (LapApp,egui::Context,Receiver<Work>){
    let mut app=LapApp::new();let ctx=egui::Context::default();design::configure(&ctx);ctx.style_mut(|s|s.animation_time=0.);
    let (work,calls)=mpsc::channel();app.worker=work;app.worker_join.take().unwrap().join().unwrap();
    (app,ctx,calls)
}
fn ready(app:&mut LapApp){
    app.setup=SetupState::Ready;app.avd_name="Synthetic_A".into();
    let settings=LaunchSettings{path:PathBuf::from("fixture"),avd:app.avd_name.clone(),grpc_port:0,headless:true,visible_graphics:VisibleGraphics::Auto,avd_root:None};
    app.runtime=Some(RuntimeInfo{control:Arc::new(ManagedEmulator::new(settings.config()).unwrap()),settings,ready:true});
}
#[test]
fn home_file_entry_needs_no_runtime_token_or_settings_and_cancel_is_quiet(){
    for w in [360.,420.] {
        let (mut app,ctx,calls)=fixture();
        click_label(&mut app,&ctx,w,"Разобрать игровой экран");
        let view=portrait_frame(&mut app,&ctx,w,vec![]);
        for label in ["Разбор игры","Открыть и разобрать PNG"]{assert!(text_at(&view,label).is_some());}
        for label in ["Разобрать текущий кадр","Обновить кадр","Учебные стенды и расчёты"]{assert!(text_at(&view,label).is_none());}
        app.guide.picks.push_back(None);
        click_label(&mut app,&ctx,w,"Открыть и разобрать PNG");
        assert!(app.guide.picks.is_empty() && app.guide.result.is_none());
        click_label(&mut app,&ctx,w,"Назад на главную");
        assert!(!app.home_inspector.open && !app.advanced_open && app.tab==Tab::Overview);
        assert!(calls.try_recv().is_err());
    }
}
#[test]
fn home_read_pins_one_runtime_and_rejects_late_answers(){
    let (mut app,ctx,calls)=fixture();ready(&mut app);
    click_label(&mut app,&ctx,420.,"Разобрать игровой экран");
    let page=portrait_frame(&mut app,&ctx,420.,vec![]);
    assert!(text_at(&page,"Только выбранный профиль: Synthetic_A").is_some());
    assert!(text_at(&page,"Закрыть просмотр").is_none());
    assert!(calls.try_recv().is_err(),"navigation must not touch the device");
    click_label(&mut app,&ctx,420.,"Разобрать текущий кадр");
    let e=match calls.try_recv().unwrap(){Work::ReadHint(e,id,GameLanguage::Russian,lap_field_guide::Focus::Any)=>{assert!(Arc::ptr_eq(&id,&app.runtime.as_ref().unwrap().control));e},_=>panic!("expected a single read-only operation")};
    assert_eq!(app.privacy.mode(),home_inspection::READ_HINT);assert!(!app.privacy.preview(e));
    click_label(&mut app,&ctx,420.,"Разобрать текущий кадр");assert!(calls.try_recv().is_err());
    app.tx.send(Event::ReadHint(e,Ok(None))).unwrap();let _=portrait_frame(&mut app,&ctx,420.,vec![]);
    assert_eq!(app.guide.result,Some(Ok(None)));assert!(app.display.is_none());assert_eq!(app.privacy.mode(),IDLE);
    click_label(&mut app,&ctx,420.,"Разобрать текущий кадр");
    let e=match calls.try_recv().unwrap(){Work::ReadHint(e,..)=>e,_=>unreachable!()};
    click_label(&mut app,&ctx,420.,"Файл PNG");
    app.tx.send(Event::ReadHint(e,Err("stale"))).unwrap();let _=portrait_frame(&mut app,&ctx,420.,vec![]);
    assert!(app.guide.result.is_none() && app.display.is_none());
    click_label(&mut app,&ctx,420.,"Текущий Android");click_label(&mut app,&ctx,420.,"Разобрать текущий кадр");
    let e=match calls.try_recv().unwrap(){Work::ReadHint(e,..)=>e,_=>unreachable!()};
    ready(&mut app); // new owned instance, even with an identical AVD name
    app.tx.send(Event::ReadHint(e,Err("wrong owner"))).unwrap();let page=portrait_frame(&mut app,&ctx,420.,vec![]);
    assert!(text_at(&page,"Открыть и разобрать PNG").is_some() && app.guide.result.is_none());
    click_label(&mut app,&ctx,420.,"Текущий Android");click_label(&mut app,&ctx,420.,"Разобрать текущий кадр");
    let e=match calls.try_recv().unwrap(){Work::ReadHint(e,..)=>e,_=>unreachable!()};
    click_label(&mut app,&ctx,420.,"План");assert_eq!(app.privacy.mode(),IDLE);
    app.tx.send(Event::ReadHint(e,Err("closed view"))).unwrap();app.drain_events(&ctx);assert!(app.guide.result.is_none());
}
#[test]
fn login_remote_unknown_or_mismatched_selection_never_offer_live_read(){
    for case in 0..5{
        let (mut app,ctx,calls)=fixture();ready(&mut app);
        match case {0=>{app.privacy.set(LOGIN);app.runtime.as_mut().unwrap().settings.headless=false;},1=>{app.privacy.set(REMOTE);app.bot_state=BotState::Running;},2=>app.runtime.as_mut().unwrap().ready=false,3=>app.avd_name="other".into(),_=>app.incident=Incident::StopUnconfirmed}
        // Feed actual Home entry pointer when visible, not the setup internals.
        click_label(&mut app,&ctx,420.,"Разобрать игровой экран");let page=portrait_frame(&mut app,&ctx,420.,vec![]);
        assert!(text_at(&page,"Открыть и разобрать PNG").is_some());assert!(text_at(&page,"Разобрать текущий кадр").is_none());
        assert!(calls.try_recv().is_err());
    }
}

#[test]
#[ignore="requires explicit public replay PNGs and a verified local OCR distribution"]
fn real_home_picker_classifies_one_public_frame_without_android(){
    let (mut app,ctx,calls)=fixture();
    click_label(&mut app,&ctx,420.,"Разобрать игровой экран");
    // Substitute only the native file chooser return. Home, source isolation,
    // asynchronous OCR using bundled files, classification and native UI are real.
    let ru=PathBuf::from(std::env::var_os("LAP_TEST_TUTORIAL_RUS_PNG").unwrap());
    let en=PathBuf::from(std::env::var_os("LAP_TEST_TUTORIAL_POSITIVE_PNG").unwrap());
    let combat=PathBuf::from(std::env::var_os("LAP_TEST_TUTORIAL_NEGATIVE_PNG").unwrap());
    for (n,(path,want)) in [(ru,Some("Обучение · забрать лекарство")),(en,Some("Обучение · таверна построена")),(combat,None)].into_iter().enumerate(){
        if n==1{click_label(&mut app,&ctx,420.,"EN");}
        if n==2{click_label(&mut app,&ctx,420.,lap_field_guide::Focus::Any.label());click_label(&mut app,&ctx,420.,lap_field_guide::Focus::Tutorial.label());}
        assert!(path.is_absolute() && path.exists());app.guide.picks.push_back(Some(path));
        click_label(&mut app,&ctx,420.,"Открыть и разобрать PNG");
        let until=std::time::Instant::now()+Duration::from_secs(45);
        while app.guide.result.is_none() && std::time::Instant::now()<until{portrait_frame(&mut app,&ctx,420.,vec![]);std::thread::sleep(Duration::from_millis(20));}
        let view=portrait_frame(&mut app,&ctx,420.,vec![]);
        let found=app.guide.result.expect("provider timed out").expect("provider failed");
        assert_eq!(found.map(|f|f.scene),want);
        assert!(text_at(&view,want.unwrap_or("Шаг обучения не распознан")).is_some());
        assert!(calls.try_recv().is_err() && app.display.is_none());
    }
}
