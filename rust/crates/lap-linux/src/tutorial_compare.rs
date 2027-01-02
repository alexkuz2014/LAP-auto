//! Two independently selected, local game frames. No emulator, Telegram,
//! persistent timeline or control handle is available on this command path.
use lap_field_guide::{
    reader::{default_provider, read_png_focused, Language},
    tutorial::stage_of,
    Finding, Focus,
};
use std::{path::Path, process::ExitCode};

const USAGE: &str = "Использование: lap-auto-linux --compare-tutorial BEFORE.png AFTER.png en|ru";

pub(super) fn run(args: &[String]) -> ExitCode {
    let [first, second, lang] = args else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let lang = match lang.as_str() {
        "en" => Language::English,
        "ru" => Language::Russian,
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    if [first, second]
        .iter()
        .any(|p| p.is_empty() || p.starts_with("--"))
    {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    let paths = [Path::new(first), Path::new(second)];
    // Reject links, FIFOs and oversized files before any expensive OCR; the
    // reader separately validates the descriptors and PNG limits when opening.
    if paths.iter().any(|p| {
        !p.symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 10 * 1024 * 1024)
    }) {
        eprintln!("Нужны два обычных локальных PNG до 10 МиБ каждый, без ссылок.");
        return ExitCode::FAILURE;
    }
    let observations = (|| {
        let ocr = default_provider(lang)?;
        Ok::<_, &'static str>([
            read_png_focused(paths[0], &ocr, Focus::Tutorial)?,
            read_png_focused(paths[1], &ocr, Focus::Tutorial)?,
        ])
    })();
    let [first, second] = match observations {
        Ok(pair) => pair,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::FAILURE;
        }
    };
    let summary = compare(first, second);
    println!("{}", summary.0);
    ExitCode::from(summary.1)
}

// The labels identify *classes of visible clues*, not session identities or a
// causal sequence. Neither the order nor the player action can be verified.
fn compare(before: Option<Finding>, after: Option<Finding>) -> (String, u8) {
    let a = before.as_ref().and_then(stage_of);
    let b = after.as_ref().and_then(stage_of);
    let observations = format!(
        "До: {}.\nПосле: {}.",
        a.as_ref()
            .map(|s| s.label_ru())
            .unwrap_or("подсказка не распознана"),
        b.as_ref()
            .map(|s| s.label_ru())
            .unwrap_or("подсказка не распознана")
    );
    let code = if a.is_some() && b.is_some() { 0 } else { 3 };
    let change = lap_field_guide::replay::tutorial_pair_message(a, b);
    let guidance = b
        .as_ref()
        .map(|s| format!("\nПосле: {}", s.guidance_ru()))
        .unwrap_or_default();
    (format!("{observations}\n{change}{guidance}\nПо двум кадрам нельзя подтвердить действие игрока или завершение обучения. Касаний не было."), code)
}
