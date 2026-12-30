//! Optional replays of the public, credited examples linked in docs/gameplay.
//! No copyrighted screenshots, accounts, inputs or Telegram credentials needed in the repo.
use lap_core::{BotExtension, Frame};
use lap_field_guide::{Focus, reader, telegram::InspectGame};
use std::collections::BTreeSet;
use std::path::PathBuf;

fn file(env: &str) -> PathBuf {
    std::env::var_os(env)
        .expect("supply the public reference locally")
        .into()
}

#[test]
#[ignore = "requires locally supplied public reference PNGs and trusted English OCR"]
fn workshop_and_receipt_through_private_telegram_command() {
    for (env, dims, cmd, expected) in [
        (
            "LAP_TEST_FUSE_PNG",
            (316, 681),
            "cloth",
            "Ткань среди материалов синтеза. Подходящей кнопки не подтверждено. Ничего не нажато.",
        ),
        (
            "LAP_TEST_COOP_REWARD_PNG",
            (548, 971),
            "gearstone",
            "Камни снаряжения в наградах операции. Подходящей кнопки не подтверждено. Ничего не нажато.",
        ),
        (
            "LAP_TEST_FOUR_TILES_PNG",
            (393, 720),
            "cloth",
            "Игровой экран не распознан. Ничего не нажато.",
        ),
    ] {
        let bytes = std::fs::read(file(env)).unwrap();
        let adapter = InspectGame::new(
            &BTreeSet::from([23]),
            move || {
                Some(Frame {
                    png: bytes.clone(),
                    width: dims.0,
                    height: dims.1,
                })
            },
            || true,
            |send| send(),
        )
        .unwrap();
        let mut replies = Vec::new();
        assert!(
            adapter.with_reply(23, &format!("/inspectgame en {cmd}"), &mut |s| replies
                .push(s.to_owned()))
        );
        assert_eq!(replies, [expected]);
    }
}

#[test]
#[ignore = "requires Linux, locally supplied city PNG and verified Russian traineddata"]
#[cfg(target_os = "linux")]
fn real_herb_hud_never_becomes_a_collect_or_amount() {
    let provider = reader::provider(
        "/usr/bin/tesseract".into(),
        file("LAP_TEST_RU_DATA_DIR"),
        reader::Language::Russian,
    )
    .unwrap();
    let result = reader::read_png_focused(&file("LAP_TEST_CITY_HUD_PNG"), &provider, Focus::Herb)
        .unwrap()
        .expect("public city reference");
    assert_eq!(result.scene, "Город · запас травы");
    assert_eq!((result.target, result.measurement), (None, None));
}
