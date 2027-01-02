//! Optional real screenshots (never bundled). See docs/gameplay/tutorial.md.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "supply the documented public reference PNGs and the packaged Russian model"]
fn external_tutorial_ui_frames() {
    use lap_field_guide::{
        reader::{self, Language},
        tutorial::{stage_of, Stage},
        Focus,
    };
    let dir = std::path::PathBuf::from(
        std::env::var_os("LAP_TUTORIAL_FRAMES").expect("reference directory"),
    );
    let ru = reader::provider(
        "/usr/bin/tesseract".into(),
        std::env::var_os("LAP_TEST_RU_DATA_DIR")
            .expect("RU data")
            .into(),
        Language::Russian,
    )
    .unwrap();
    let en = reader::default_provider(Language::English).unwrap();
    for (name, expected, p) in [
        ("chumnoj-doktor", Some(Stage::Prologue), &ru),
        ("ochered", Some(Stage::MedicineObjective), &ru),
        ("lekarstvo", Some(Stage::MedicineWait), &ru),
        ("seliya-lechenie", Some(Stage::CeliaTreatment), &ru),
        ("bs-3", Some(Stage::TavernReward), &en),
        ("nagrada", None, &ru),
        ("palata", None, &ru),
        ("bs-4", None, &en),
        ("bs-5", None, &en),
    ] {
        for focus in [Focus::Tutorial, Focus::Any] {
            let v = reader::read_png_focused(&dir.join(format!("{name}.png")), p, focus).unwrap();
            let stage = v.as_ref().and_then(stage_of);
            assert_eq!(stage, expected, "{name} / {focus:?}: {v:?}");
        }
    }
}

/// Deterministically derive phone-size cases; neither the PNGs nor the crops are bundled.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "same opt-in public references as external_tutorial_ui_frames"]
fn reduced_phone_frames_and_hidden_counter() {
    use image::imageops::{resize, FilterType};
    use lap_field_guide::{
        reader::{self, Language},
        tutorial::{stage_of, Stage},
        Focus,
    };
    let dir = std::path::PathBuf::from(std::env::var_os("LAP_TUTORIAL_FRAMES").unwrap());
    let ru = reader::provider(
        "/usr/bin/tesseract".into(),
        std::env::var_os("LAP_TEST_RU_DATA_DIR").unwrap().into(),
        Language::Russian,
    )
    .unwrap();
    let en = reader::default_provider(Language::English).unwrap();
    for (name, p, expected) in [
        ("ochered", &ru, Some(Stage::MedicineObjective)),
        ("lekarstvo", &ru, Some(Stage::MedicineWait)),
        ("chumnoj-doktor", &ru, Some(Stage::Prologue)),
        ("bs-3", &en, Some(Stage::TavernReward)),
        ("bs-4", &en, None),
        ("bs-5", &en, None),
        ("palata", &ru, None),
        ("nagrada", &ru, None),
    ] {
        let src = image::open(dir.join(format!("{name}.png")))
            .unwrap()
            .to_rgba8();
        for w in [320u32, 360] {
            let h = ((u64::from(src.height()) * u64::from(w) + u64::from(src.width() / 2))
                / u64::from(src.width())) as u32;
            let mut scaled = resize(&src, w, h, FilterType::Lanczos3);
            let parse = |rgba: &image::RgbaImage| {
                reader::read_focused_while(w, h, rgba.as_raw(), p, Focus::Tutorial, || true)
                    .unwrap()
                    .as_ref()
                    .and_then(stage_of)
            };
            assert_eq!(parse(&scaled), expected, "{name} at {w}x{h}");
            if name == "ochered" {
                // Leave the entire objective and marker untouched but redact its number.
                for y in h * 164 / 1000..h * 179 / 1000 {
                    for x in w * 523 / 1000..w * 600 / 1000 {
                        scaled.put_pixel(x, y, image::Rgba([74, 80, 87, 255]));
                    }
                }
                assert_eq!(parse(&scaled), None, "no visible count at {w}x{h}");
            }
        }
    }
}
