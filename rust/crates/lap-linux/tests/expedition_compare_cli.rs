use std::{path::Path, process::Command};

fn cli() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_lap-auto-linux"));
    c.env_clear()
        .env("BOT_TOKEN", "LAP-PRIVATE-TEST")
        .env("AVD_NAME", "@INVALID");
    c
}

#[test]
fn offline_pair_refuses_invalid_arguments_before_runtime_or_ocr() {
    assert!(
        String::from_utf8_lossy(&cli().arg("--help").output().unwrap().stdout)
            .contains("--compare-expedition BEFORE.png AFTER.png en|ru")
    );
    for (args, code) in [
        (vec!["--compare-expedition"], 2),
        (
            vec!["--compare-expedition", "LAP-PRIVATE-FILE", "--start", "en"],
            2,
        ),
        (
            vec![
                "--compare-expedition",
                "missing",
                "LAP-PRIVATE-FILE",
                "ru",
                "--start",
            ],
            2,
        ),
        (
            vec!["--compare-expedition", "missing", "LAP-PRIVATE-FILE", "ja"],
            2,
        ),
        (
            vec!["--compare-expedition", "missing", "LAP-PRIVATE-FILE", "en"],
            1,
        ),
    ] {
        let out = cli().args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(code));
        let msg = String::from_utf8(out.stderr).unwrap();
        assert!(!msg.contains("PRIVATE") && !msg.contains("BOT_TOKEN") && out.stdout.is_empty());
    }
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires LAP_TEST_RALLY_FRAMES with public RU card/mail and installed Russian OCR"]
fn real_two_frames_in_reverse_order_do_not_create_a_new_battle() {
    let d = std::env::var_os("LAP_TEST_RALLY_FRAMES").unwrap();
    let d = Path::new(&d);
    let card = d.join("game-rally-thief-panel.png");
    let mail = d.join("game-rally-battle-report.png");
    // These independently published captures differ by 5px in height.
    // They must not be silently rescaled or attributed to one attempt.
    for (a, b, expected, needle) in [
        (&card, &card, 0, "предложение"),
        (&mail, &mail, 0, "уже содержит"),
        (&card, &mail, 3, "одинаковые"),
        (&mail, &card, 3, "одинаковые"),
    ] {
        let out = cli()
            .arg("--compare-expedition")
            .arg(a)
            .arg(b)
            .arg("ru")
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert_eq!(out.status.code(), Some(expected), "{text}");
        assert!(
            out.stderr.is_empty() && text.contains(needle) && text.ends_with("Ничего не нажато.\n")
        );
        assert!(!text.contains("x=") && !text.contains("PRIVATE"));
    }
}
