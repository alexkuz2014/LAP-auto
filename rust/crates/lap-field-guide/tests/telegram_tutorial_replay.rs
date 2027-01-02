//! Exercise the real read-only, one-owner adapter with a real OCR provider but
//! no network, token or device. The public reference is not redistributed.
use lap_core::BotExtension;
#[cfg(target_os = "linux")]
use lap_core::Frame;
use lap_field_guide::telegram::InspectGame;
use std::collections::BTreeSet;
#[cfg(target_os = "linux")]
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires LAP_TEST_TUTORIAL_A_PNG, optional LAP_TEST_TUTORIAL_LANG=en|ru, and matching local OCR"]
fn authorized_tutorial_once_and_unknown_non_game() {
    fn replay(bytes: Vec<u8>, args: &str) -> String {
        let w = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
        let h = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
        let captures = Arc::new(AtomicUsize::new(0));
        let counted = captures.clone();
        let lease = Arc::new(AtomicUsize::new(0));
        let active = lease.clone();
        let adapter = InspectGame::new(
            &BTreeSet::from([23]),
            move || {
                counted.fetch_add(1, Ordering::SeqCst);
                Some(Frame {
                    png: bytes.clone(),
                    width: w,
                    height: h,
                })
            },
            || true,
            move |deliver| {
                active.store(1, Ordering::SeqCst);
                deliver();
                deliver();
                active.store(0, Ordering::SeqCst);
            },
        )
        .unwrap();
        assert!(adapter.with_reply(24, args, &mut |_| panic!("different owner")));
        assert_eq!(captures.load(Ordering::SeqCst), 0);
        let mut replies = Vec::new();
        assert!(adapter.with_reply(23, args, &mut |r| {
            assert_eq!(lease.load(Ordering::SeqCst), 1);
            replies.push(r.to_owned());
        }));
        assert_eq!(captures.load(Ordering::SeqCst), 1);
        assert_eq!(replies.len(), 1);
        replies.remove(0)
    }
    let bytes = std::fs::read(
        std::env::var_os("LAP_TEST_TUTORIAL_A_PNG").expect("public tutorial reference"),
    )
    .unwrap();
    let command = match std::env::var("LAP_TEST_TUTORIAL_LANG").as_deref() {
        Ok("ru") => "/inspectgame ru tutorial",
        Ok("en") | Err(_) => "/inspectgame en tutorial",
        Ok(_) => panic!("expected en or ru"),
    };
    let result = replay(bytes, command);
    assert!(
        result.starts_with("Обучение · ") && result.ends_with("Ничего не нажато."),
        "{result}"
    );
    assert!(!result.contains("x=") && !result.contains("y=") && !result.contains("http"));
    let blank = include_bytes!("../fixtures/ocr-latin.png").to_vec();
    let unknown = replay(blank, command);
    assert_eq!(unknown,"Подсказка обучения не распознана. Это не означает, что обучение закончено. Ничего не нажато.");
}

#[test]
fn tutorial_does_not_capture_for_wrong_owner_revoked_session_or_invalid_syntax() {
    for active in [true, false] {
        let adapter = InspectGame::new(
            &BTreeSet::from([23]),
            || panic!("no capture"),
            move || active,
            |send| send(),
        )
        .unwrap();
        assert!(
            adapter.with_reply(99, "/inspectgame en tutorial", &mut |_| panic!(
                "wrong owner"
            ))
        );
        let mut replies = vec![];
        assert!(
            adapter.with_reply(23, "/inspectgame en tutorial --PRIVATE", &mut |s| replies
                .push(s.to_owned()))
        );
        if active {
            assert_eq!(replies.len(), 1);
            assert!(
                replies[0].contains("/inspectgame en tutorial") && !replies[0].contains("PRIVATE")
            );
        } else {
            assert!(replies.is_empty());
            assert!(adapter.with_reply(23, "/inspectgame en tutorial", &mut |_| panic!("revoked")));
        }
    }
}
