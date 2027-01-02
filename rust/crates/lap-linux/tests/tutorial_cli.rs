use std::{path::Path, process::Command};

fn cli() -> Command {
    let mut cli = Command::new(env!("CARGO_BIN_EXE_lap-auto-linux"));
    cli.env_clear()
        .env("BOT_TOKEN", "NO-SECRET-SHOULD-LEAVE")
        .env("AVD_NAME", "@INVALID");
    cli
}

#[test]
fn help_and_error_cases_never_load_or_leak_config() {
    let out = cli().arg("--help").output().unwrap();
    let help = String::from_utf8(out.stdout).unwrap();
    assert!(
        help.contains("expedition|tutorial]")
            && help.contains("--compare-tutorial BEFORE.png AFTER.png en|ru")
    );
    for args in [
        &["--compare-tutorial"][..],
        &["--compare-tutorial", "first.png", "second.png", "fr"],
        &["--compare-tutorial", "first.png", "--start", "en"],
        &[
            "--compare-tutorial",
            "first.png",
            "second.png",
            "en",
            "--start",
        ],
    ] {
        let out = cli().args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(2));
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(err.contains("Использование:"));
        assert!(!err.contains("NO-SECRET") && !err.contains("first.png") && out.stdout.is_empty());
    }
    let missing = cli()
        .args([
            "--compare-tutorial",
            "/not-available/PRIVATE-NAME.png",
            "also-missing.png",
            "en",
        ])
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(1));
    let err = String::from_utf8(missing.stderr).unwrap();
    assert!(err.contains("локальных PNG") && !err.contains("PRIVATE"));
}

fn non_game() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../lap-field-guide/fixtures/ocr-latin.png"
    ))
}
#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires system English Tesseract, original non-game PNG"]
fn unknown_before_and_after_stays_unknown() {
    let one = cli()
        .arg("--inspect-game-image")
        .arg(non_game())
        .args(["en", "tutorial"])
        .output()
        .unwrap();
    assert_eq!(one.status.code(), Some(3));
    assert!(String::from_utf8(one.stdout)
        .unwrap()
        .contains("не означает, что обучение закончено"));
    let two = cli()
        .arg("--compare-tutorial")
        .arg(non_game())
        .arg(non_game())
        .arg("en")
        .output()
        .unwrap();
    assert_eq!(two.status.code(), Some(3));
    let text = String::from_utf8(two.stdout).unwrap();
    assert!(
        text.contains("Смену подсказки установить нельзя.") && text.contains("Касаний не было.")
    );
    assert!(!text.contains("HARVEST") && two.stderr.is_empty());
}

#[cfg(target_os = "linux")]
fn compare_refs(first: &Path, second: &Path, lang: &str) -> (Option<i32>, String) {
    let out = cli()
        .arg("--compare-tutorial")
        .arg(first)
        .arg(second)
        .arg(lang)
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("нельзя подтвердить действие игрока или завершение обучения")
            && out.stderr.is_empty(),
        "{text}"
    );
    (out.status.code(), text)
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires LAP_TEST_TUTORIAL_A_PNG, public English reference and system Tesseract"]
fn real_hint_same_and_disappearing_are_not_completion() {
    let a = std::env::var_os("LAP_TEST_TUTORIAL_A_PNG")
        .expect("first documented English tutorial fixture");
    let a = Path::new(&a);
    let (status, result) = compare_refs(a, a, "en");
    assert_eq!(status, Some(0));
    assert!(result.contains("один тип подсказки"));
    let (status, result) = compare_refs(a, non_game(), "en");
    assert_eq!(status, Some(3));
    assert!(result.contains("После: подсказка не распознана."));
    // Do not suggest following the previously visible clue after it vanishes.
    assert_eq!(result.matches("После:").count(), 1);
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires two different documented public clues in one language and system OCR for that language"]
fn different_visible_clues_are_not_an_action_receipt() {
    let a =
        std::env::var_os("LAP_TEST_TUTORIAL_FIRST_PNG").expect("first documented tutorial frame");
    let b =
        std::env::var_os("LAP_TEST_TUTORIAL_SECOND_PNG").expect("second different tutorial frame");
    let lang = std::env::var("LAP_TEST_TUTORIAL_LANG").expect("en or ru");
    let (status, result) = compare_refs(Path::new(&a), Path::new(&b), &lang);
    assert_eq!(status, Some(0));
    assert!(result.contains("разные типы подсказок"));
}
