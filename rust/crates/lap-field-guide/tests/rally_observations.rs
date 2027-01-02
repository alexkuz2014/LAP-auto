//! Local replay; this test never downloads screenshots and never issues any input.
#[cfg(target_os = "linux")]
mod frames {
    use lap_field_guide::{
        reader::{self, Language},
        Focus,
    };
    use std::{env, path::PathBuf};
    #[test]
    #[ignore = "requires LAP_TEST_RALLY_FRAMES, LAP_TEST_RU_DATA_DIR; see thief-rally-observations.md"]
    fn public_full_frames_remain_distinct_with_no_target_or_credited_reward() {
        let dir = PathBuf::from(env::var_os("LAP_TEST_RALLY_FRAMES").unwrap());
        let provider = reader::provider(
            "/usr/bin/tesseract".into(),
            env::var_os("LAP_TEST_RU_DATA_DIR").unwrap().into(),
            Language::Russian,
        )
        .unwrap();
        for (name, expected) in [
            (
                "game-rally-thief-panel.png",
                "Главарь воров: карточка штурма",
            ),
            (
                "game-rally-battle-report.png",
                "Почта: отчёт о бое с главарём воров",
            ),
            ("game-rally-thief-hunt.png", "Охота на воров: экран поиска"),
        ] {
            for focus in [Focus::Expedition, Focus::Any] {
                let r = reader::read_png_focused(&dir.join(name), &provider, focus)
                    .unwrap()
                    .unwrap_or_else(|| panic!("{name} in {focus:?}: unknown"));
                assert_eq!(
                    (r.scene, r.target, r.measurement),
                    (expected, None, None),
                    "{name} in {focus:?}"
                );
            }
        }
        for (stem, expected) in [
            ("game-rally-thief-panel", "Главарь воров: карточка штурма"),
            (
                "game-rally-battle-report",
                "Почта: отчёт о бое с главарём воров",
            ),
            ("game-rally-thief-hunt", "Охота на воров: экран поиска"),
        ] {
            for width in [320, 360] {
                let name = format!("{stem}-{width}.png");
                let r = reader::read_png_focused(&dir.join(&name), &provider, Focus::Expedition)
                    .unwrap()
                    .unwrap_or_else(|| panic!("{name}: unknown"));
                assert_eq!(
                    (r.scene, r.target, r.measurement),
                    (expected, None, None),
                    "{name}"
                );
            }
        }
        for name in ["game-rally-dispatch.png", "game-rally-hunt-map.png"] {
            for focus in [Focus::Expedition, Focus::Any] {
                let r = reader::read_png_focused(&dir.join(name), &provider, focus).unwrap();
                assert!(
                    r.is_none_or(|f| !matches!(
                        f.scene,
                        "Главарь воров: карточка штурма"
                            | "Почта: отчёт о бое с главарём воров"
                            | "Охота на воров: экран поиска"
                    )),
                    "{name} in {focus:?}: unrelated squad/map screen misidentified"
                );
            }
        }
    }
}
