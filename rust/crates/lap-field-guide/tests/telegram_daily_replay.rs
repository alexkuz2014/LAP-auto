//! Optional end-to-end replay, without a Telegram API token, networking or device.
//! See docs/gameplay/daily.md for the public 548x966 reference; no screenshot shipped.
use lap_core::{BotExtension, Frame};
use lap_field_guide::telegram::InspectGame;
use std::collections::BTreeSet;

#[test]
#[ignore = "requires full reference PNG supplied locally and trusted English OCR"]
fn actual_daily_png_through_owner_command() {
    let path = std::env::var_os("LAP_TEST_DAILY_PNG").expect("supply the public reference");
    let bytes = std::fs::read(path).unwrap();
    let adapter = InspectGame::new(
        &BTreeSet::from([23]),
        move || {
            Some(Frame {
                png: bytes.clone(),
                width: 548,
                height: 966,
            })
        },
        || true,
        |send| send(),
    )
    .unwrap();
    let mut replies = vec![];
    assert!(adapter.with_reply(23, "/inspectgame en", &mut |r| replies.push(r.to_owned())));
    assert_eq!(
        replies,
        ["Ежедневные задания. Обнаружена подходящая кнопка. Ничего не нажато."]
    );
}
