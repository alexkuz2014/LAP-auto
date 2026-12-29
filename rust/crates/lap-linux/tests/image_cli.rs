use std::process::Command;

fn cli() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_lap-auto-linux"));
    c.env_clear()
        .env("BOT_TOKEN", "INVALID-PRIVATE-TEST")
        .env("AVD_NAME", "@BAD");
    c
}

#[test]
fn separate_image_mode_has_help_and_validates_arity_before_loading_settings() {
    let help = cli().arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("--inspect-game-image"));
    for a in [
        &["--inspect-game-image"][..],
        &["--inspect-game-image", "a.png", "cs"],
        &["--inspect-game-image", "a.png", "en", "--start"],
        &["--inspect-game-image", "--visible", "en"],
    ] {
        let o = cli().args(a).output().unwrap();
        assert_eq!(o.status.code(), Some(2));
        let e = String::from_utf8_lossy(&o.stderr);
        assert!(e.contains("--inspect-game-image FILE.png en|ru"));
        assert!(!e.contains("INVALID-PRIVATE-TEST"));
    }
}

#[test]
fn missing_input_stops_without_reading_bot_settings_or_disclosing_path() {
    let o = cli()
        .args([
            "--inspect-game-image",
            "/lap-not-found/PRIVATE-FILENAME.png",
            "en",
        ])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(!err.contains("BOT_TOKEN") && !err.contains("PRIVATE-FILENAME"));
    assert!(o.stdout.is_empty());
}

#[cfg(unix)]
#[test]
fn non_regular_file_or_symlink_never_reaches_ocr() {
    use std::{fs, os::unix::fs::symlink};
    let d = std::env::temp_dir().join(format!("lap-img-link-{}", std::process::id()));
    fs::create_dir(&d).unwrap();
    let link = d.join("symlink.png");
    symlink("/dev/null", &link).unwrap();
    let output = cli()
        .arg("--inspect-game-image")
        .arg(&link)
        .arg("en")
        .output()
        .unwrap();
    fs::remove_file(link).unwrap();
    fs::remove_dir(d).unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("не ссылку"));
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires installed system English Tesseract; creates a blank original fixture"]
fn real_png_without_game_ui_is_unknown_and_never_prompts() {
    // Original blank white 160×320, 1-bit PNG. Not a game screenshot.
    const WHITE: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0x0d, 0x49, 0x48, 0x44, 0x52, 0,
        0, 0, 0xa0, 0, 0, 1, 0x40, 1, 0, 0, 0, 0, 0x13, 0x87, 0x4a, 0xb6, 0, 0, 0, 0x2a, 0x49,
        0x44, 0x41, 0x54, 0x58, 0xc3, 0xed, 0xc8, 0x31, 1, 0, 0, 0x0c, 2, 0x20, 0xfb, 0x97, 0xd6,
        2, 0x6b, 0x30, 0x38, 0x49, 0x0f, 0x91, 0x52, 0x4a, 0x29, 0xa5, 0x94, 0x52, 0x4a, 0x29,
        0xa5, 0x94, 0x52, 0x4a, 0x29, 0xa5, 0x94, 0x5f, 0x73, 0x22, 0x05, 0xe8, 0x69, 0x74, 0x49,
        0x55, 0x9f, 0, 0, 0, 0, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    use std::{fs, io::Write};
    let d = std::env::temp_dir().join(format!("lap-img-fixture-{}", std::process::id()));
    fs::create_dir(&d).unwrap();
    let path = d.join("blank.png");
    let mut f = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)
        .unwrap();
    f.write_all(WHITE).unwrap();
    drop(f);
    let o = cli()
        .arg("--inspect-game-image")
        .arg(&path)
        .arg("en")
        .output()
        .unwrap();
    fs::remove_file(path).unwrap();
    fs::remove_dir(d).unwrap();
    assert_eq!(o.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&o.stdout).contains("Касаний не было."));
    assert!(o.stderr.is_empty());
}

#[test]
fn three_distinct_city_stocks_run_offline_through_shipping_cli(){
    let out=cli().args(["--demo-city-stock","all"]).output().unwrap();
    assert!(out.status.success());
    let text=String::from_utf8_lossy(&out.stdout);
    for marker in ["Только автономный стенд","Зерно","620 → 800","Древесина","1200 → 1575","Травы","90 → 138"]{assert!(text.contains(marker),"{marker}");}
    let separate=cli().args(["--demo-city-stock","workshops"]).output().unwrap();
    let w=String::from_utf8_lossy(&separate.stdout);
    assert!(separate.status.success() && w.contains("Противоядие") && w.contains("Ткань") && w.contains("Камни снаряжения") && !w.contains("Зерно"));
    let plan=cli().args(["--world-plan","herb","100","200","60","50","free","idle"]).output().unwrap();
    assert!(plan.status.success() && String::from_utf8_lossy(&plan.stdout).contains("не более 50 ед."));
    assert_eq!(cli().args(["--demo-city-stock","gold"]).status().unwrap().code(),Some(2));
}