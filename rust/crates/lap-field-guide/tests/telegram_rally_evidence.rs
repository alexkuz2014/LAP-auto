//! This uses the real inspection adapter with a private in-process responder.
//! There is no network transport, token, Android guest, or game account.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires LAP_TEST_RALLY_FRAMES and installed system Russian Tesseract"]
fn fixed_owner_replies_distinguish_card_from_group_mail_without_game_data() {
    use lap_core::{BotExtension, Frame};
    use lap_field_guide::telegram::InspectGame;
    use std::{
        collections::BTreeSet,
        path::Path,
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
    };
    let d = std::env::var_os("LAP_TEST_RALLY_FRAMES").unwrap();
    let d = Path::new(&d);
    for (name, expected) in [
        ("game-rally-thief-panel.png", "Открыта карточка главаря воров с предложением штурма. Результат боя и получение добычи не подтверждены. Ничего не нажато."),
        ("game-rally-battle-report.png", "В почте открыт отчёт о групповом бое с главарём воров. Он не подтверждает исход текущего одиночного боя или состояние вашего отряда. Ничего не нажато."),
    ] {
        let bytes = std::fs::read(d.join(name)).unwrap();
        let w = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
        let h = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
        let count = Arc::new(AtomicUsize::new(0));
        let capture_count = count.clone();
        let m = InspectGame::new(&BTreeSet::from([37]), move || {
            capture_count.fetch_add(1, Ordering::SeqCst);
            Some(Frame { png: bytes.clone(), width:w, height:h })
        }, || true, |send| { send(); send(); }).unwrap();
        assert!(m.with_reply(41, "/inspectgame ru expedition", &mut |_| panic!("wrong owner")));
        assert_eq!(count.load(Ordering::SeqCst), 0);
        let mut replies = Vec::new();
        assert!(m.with_reply(37, "/inspectgame ru expedition", &mut |s|replies.push(s.to_owned())));
        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert_eq!(replies, [expected]);
    }
}
