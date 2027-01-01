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
