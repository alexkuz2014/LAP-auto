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
