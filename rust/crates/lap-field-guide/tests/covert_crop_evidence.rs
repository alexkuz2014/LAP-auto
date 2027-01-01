//! Optional public-frame replay; images are not distributed or downloaded.
#[cfg(target_os = "linux")]
#[test]
#[ignore="requires local public guide crop and two independent negative crops, RU OCR"]
fn gold_card_is_offer_not_result_or_server() {
    use lap_field_guide::{reader, Focus};
    let read = |key| {
        let p = reader::provider("/usr/bin/tesseract".into(), std::env::var_os("LAP_TEST_RU_DATA_DIR").expect("trusted RU data dir").into(), reader::Language::Russian).unwrap();
        let file=std::env::var_os(key).expect("locally supplied documented public image");
        reader::read_png_focused(std::path::Path::new(&file), &p, Focus::Expedition).unwrap()
    };
    let f=read("LAP_TEST_COVERT_GOLD").expect("public original gold card");
    assert_eq!(f.scene,"Тайная операция: фрагмент карточки добычи");
    assert_eq!((f.target,f.measurement),(None,None));
    for v in ["LAP_TEST_COVERT_TIMER","LAP_TEST_COVERT_RIVAL"] {
        assert!(read(v).is_none());
    }
}
