//! Optional capture replay. This only tests the documented public EN *search*
//! panel; the panel conveys no battle outcome and cannot attest squad health.
use lap_field_guide::{reader, Focus};
#[test]
#[cfg(target_os = "linux")]
#[ignore = "requires LAP_TEST_THIEF_EVENT_PNG and local trusted English OCR"]
fn event_next_wave_is_not_a_battle_outcome() {
    let path=std::env::var_os("LAP_TEST_THIEF_EVENT_PNG").expect("public Thief Hunt reference");
    let provider=reader::provider("/usr/bin/tesseract".into(),"/usr/share/tesseract-ocr/5/tessdata".into(),
        reader::Language::English).unwrap();
    let result=reader::read_png_focused(std::path::Path::new(&path),&provider,Focus::Any)
        .unwrap().expect("locally supplied image, documented public panel");
    assert_eq!(result.scene,"Охота на воров: экран поиска");
    assert_eq!((result.measurement,result.target),(None,None));
}

#[test]
#[cfg(target_os = "linux")]
#[ignore = "requires LAP_TEST_THIEF_RU_PNG and LAP_TEST_RU_DATA_DIR"]
fn russian_overview_is_not_a_battle_outcome() {
    let path=std::env::var_os("LAP_TEST_THIEF_RU_PNG").expect("public RU Thief Hunt reference");
    let provider=reader::provider("/usr/bin/tesseract".into(),std::env::var_os("LAP_TEST_RU_DATA_DIR").unwrap().into(),reader::Language::Russian).unwrap();
    let result=reader::read_png_focused(std::path::Path::new(&path),&provider,Focus::Any)
        .unwrap().expect("public RU event reference");
    assert_eq!(result.scene,"Поиск вора: обзор события");
    assert_eq!((result.measurement,result.target),(None,None));
}

#[test]
#[cfg(target_os = "linux")]
#[ignore = "requires two public RU leader references and LAP_TEST_RU_DATA_DIR"]
fn leader_map_and_group_report_are_not_solo_thief_panels() {
    let provider=reader::provider("/usr/bin/tesseract".into(),std::env::var_os("LAP_TEST_RU_DATA_DIR").unwrap().into(),reader::Language::Russian).unwrap();
    for var in ["LAP_TEST_LEADER_MAIL_PNG","LAP_TEST_LEADER_PANEL_PNG"] {
        let path=std::env::var_os(var).expect("supply the public leader reference");
        let result=reader::read_png_focused(std::path::Path::new(&path),&provider,Focus::Any).unwrap();
        assert!(result.is_none_or(|r| r.target.is_none() && !matches!(r.scene, "Поиск вора: обзор события"|"Охота на воров: экран поиска")));
    }
}
