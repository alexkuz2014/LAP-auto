//! Exercise the real manual SDK widgets without opening either fixture AVD.
use super::*;

fn frame(app: &mut LapApp, ctx: &egui::Context, events: Vec<egui::Event>) -> egui::FullOutput {
    ctx.run(egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(390., 1200.))),
        events, ..Default::default()
    }, |ctx| { egui::CentralPanel::default().show(ctx, |ui| app.manual_sdk(ui)); })
}

fn click(app: &mut LapApp, ctx: &egui::Context, label: &str) {
    let pos = frame(app, ctx, vec![]).shapes.iter().find_map(|s| match &s.shape {
        egui::Shape::Text(t) if t.galley.text() == label => {
            let at = t.visual_bounding_rect().center();
            s.clip_rect.contains(at).then_some(at)
        },
        _ => None,
    }).unwrap_or_else(|| panic!("missing visible label: {label}"));
    for pressed in [true, false] {
        frame(app, ctx, vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default()
        }]);
    }
}

#[test]
fn changing_avd_folder_or_sdk_never_reuses_previous_profile_name_or_port() {
    for edit_sdk_path in [false, true] {
        let mut app = LapApp::new();
        let (worker, requests) = mpsc::channel();
        app.worker = worker;
        app.worker_join.take().unwrap().join().unwrap();
        let ctx = egui::Context::default();
        design::configure(&ctx);
        ctx.style_mut(|s| s.animation_time = 0.);
        app.emulator_path = "fixture-sdk-A".into();
        app.avd_root = Some("private-profile-directory-A".into());
        app.avd_name = "SameName".into();
        app.avd_choices = vec!["SameName".into()];
        app.grpc_port = "8557".into();
        app.setup = SetupState::Ready;
        app.last_launch_headless = Some(false);
        app.observed_graphics = VisibleGraphicsObservation::SoftwareAdapterReported;
        if edit_sdk_path {
            click(&mut app, &ctx, "fixture-sdk-A");
            frame(&mut app, &ctx, vec![egui::Event::Text("x".into())]);
            assert_ne!(app.emulator_path, "fixture-sdk-A");
        } else {
            click(&mut app, &ctx, "Стандартная папка AVD");
        }

        assert!(app.avd_name.is_empty(), "a name from source A is not consent for source B");
        assert!(app.avd_root.is_none() && app.avd_choices.is_empty());
        assert_eq!(app.grpc_port, "0");
        assert!(app.setup == SetupState::Unknown && app.last_launch_headless.is_none());
        assert_eq!(app.observed_graphics, VisibleGraphicsObservation::Unknown);
        for button in ["Запустить выбранный AVD", "Видимый Google-вход"] {
            click(&mut app, &ctx, button);
        }
        assert!(requests.try_recv().is_err(), "neither mode can launch an unselected AVD");
        assert!(app.launch_settings(true).is_none() && app.launch_settings(false).is_none());

        // The user explicitly types the same spelling at the *new* source.
        // This is a new selection, not a transfer of an old guest or binding.
        click(&mut app, &ctx, "Имя AVD");
        frame(&mut app, &ctx, vec![egui::Event::Text("SameName".into())]);
        click(&mut app, &ctx, "Видимый Google-вход");
        let Ok(Work::Reconfigure(_, settings, _)) = requests.try_recv() else { panic!("no new launch request"); };
        assert_eq!(settings.path, PathBuf::from(&app.emulator_path));
        assert_eq!(settings.avd, "SameName");
        assert_eq!(settings.grpc_port, 0);
        assert!(settings.avd_root.is_none() && !settings.headless);
        assert!(requests.try_recv().is_err());
    }
}

#[test]
fn refreshed_inventory_retains_matching_profile_but_never_substitutes_a_missing_one() {
    for names in [vec![], vec!["Other"], vec!["A", "B"], vec!["Other", "Expected"]] {
        let mut app = LapApp::new();
        let (worker, requests) = mpsc::channel();
        app.worker = worker;
        app.worker_join.take().unwrap().join().unwrap();
        let ctx = egui::Context::default();
        design::configure(&ctx);
        ctx.style_mut(|s| s.animation_time = 0.);
        app.emulator_path = "fixture-sdk".into();
        app.avd_root = Some("fixture-root".into());
        app.avd_name = "Expected".into();
        app.avd_choices = vec!["Expected".into()];
        app.grpc_port = "8557".into();
        click(&mut app, &ctx, "Найти AVD");
        let Ok(Work::ListAvds(path, root)) = requests.try_recv() else { panic!("no list request"); };
        let present = names.contains(&"Expected");
        let names = names.into_iter().map(str::to_owned).collect::<Vec<_>>();
        app.tx.send(Event::Avds(path,root,Ok(names.clone()))).unwrap();
        app.drain_events(&ctx);
        assert_eq!(app.avd_choices, names);
        if present {
            assert_eq!(app.avd_name, "Expected");
            assert_eq!(app.grpc_port, "8557");
        } else {
            assert!(app.avd_name.is_empty(), "a refreshed list no longer contains Expected");
            assert_eq!(app.grpc_port, "0");
            for button in ["Запустить выбранный AVD", "Видимый Google-вход"] {
                click(&mut app, &ctx, button);
            }
            assert!(requests.try_recv().is_err(), "never silently select a replacement");
            assert!(app.avd_root.is_some(), "refreshing the list does not change the root");
            if names.len() == 1 {
                click(&mut app, &ctx, "Найти AVD");
                let Ok(Work::ListAvds(path, root)) = requests.try_recv() else { panic!("no refresh"); };
                app.tx.send(Event::Avds(path,root,Ok(names.clone()))).unwrap();
                app.drain_events(&ctx);
                assert!(app.avd_name.is_empty(), "refresh is not explicit consent to change guest");
                click(&mut app, &ctx, "Выберите AVD");
                click(&mut app, &ctx, "Other");
                assert_eq!(app.avd_name, "Other");
                assert!(requests.try_recv().is_err(), "selecting does not launch the AVD");
            }
        }
    }
}
