//! Independent, optional replay of public game frames. Nothing is downloaded or bundled.
#[cfg(target_os = "linux")]
mod frames {
    use lap_field_guide::{reader, Focus, Measurement};
    fn read(path:&str, language:reader::Language)->Option<lap_field_guide::Finding>{
        let dir=if matches!(language,reader::Language::Russian){std::env::var_os("LAP_TEST_RU_DATA_DIR").expect("trusted RU data dir").into()}else{std::path::PathBuf::from("/usr/share/tesseract-ocr/5/tessdata")};
        let p=reader::provider("/usr/bin/tesseract".into(),dir,language).unwrap();
        let file=std::env::var_os(path).expect("locally supplied documented public image");
        reader::read_png_focused(std::path::Path::new(&file),&p,Focus::Expedition).unwrap()
    }
    #[test] #[ignore="requires external public frames and local Tesseract RU/EN"]
    fn manifest_and_directory_are_not_receipts(){
        for (var,lang,scene) in [
            ("LAP_TEST_CARAVAN_RU",reader::Language::Russian,"Караван: карточка груза"),
            ("LAP_TEST_CARAVAN_EN",reader::Language::English,"Чужие караваны: список"),
        ]{
            let f=read(var,lang).expect("public caravan observation");
            assert_eq!(f.scene,scene);assert_eq!((f.target,f.measurement),(None,None));
        }
    }
    #[test] #[ignore="requires three external public Korpez video frames and installed English OCR"]
    fn history_mix_is_not_the_current_raids_receipt(){
        let f=read("LAP_TEST_CARAVAN_HISTORY",reader::Language::English).expect("dated caravan history");
        assert_eq!(f.scene,"Караваны: история атак");assert_eq!((f.target,f.measurement),(None,None));
        for v in ["LAP_TEST_CARAVAN_PREVIEW","LAP_TEST_CARAVAN_RECLAIM"] {
            assert!(read(v,reader::Language::English).is_none_or(|r|r.scene!="Караваны: история атак" && r.target.is_none()));
        }
    }
    #[test] #[ignore="requires external public covert map and local Tesseract RU"]
    fn map_number_is_not_owner_and_timer_is_not_a_raid(){
        let f=read("LAP_TEST_COVERT_MAP",reader::Language::Russian).expect("public covert map");
        assert_eq!(f.scene,"Карта королевства: добыча тайной операции");
        assert_eq!((f.target,f.measurement),(None,Some(Measurement::CovertMapKingdom(243))));
        assert!(read("LAP_TEST_COVERT_NEGATIVE",reader::Language::Russian).is_none());
    }
}
