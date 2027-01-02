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
