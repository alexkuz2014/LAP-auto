//! Two independently selected, local game frames. No emulator, Telegram,
//! persistent timeline or control handle is available on this command path.
use lap_field_guide::{
    reader::{default_provider, read_png_focused, Language},
    tutorial::stage_of,
    Finding, Focus,
};
use std::{path::Path, process::ExitCode};

const TUTORIAL_USAGE: &str =
    "Использование: lap-auto-linux --compare-tutorial BEFORE.png AFTER.png en|ru";

const EXPEDITION_USAGE: &str =
    "Использование: lap-auto-linux --compare-expedition BEFORE.png AFTER.png en|ru";

fn inputs<'a>(args: &'a [String], usage: &str) -> Result<([&'a Path; 2], Language), ExitCode> {
    let [first, second, lang] = args else {
        eprintln!("{usage}");
        return Err(ExitCode::from(2));
    };
    let lang = match lang.as_str() {
        "en" => Language::English,
        "ru" => Language::Russian,
        _ => {
            eprintln!("{usage}");
            return Err(ExitCode::from(2));
        }
    };
    if [first, second]
        .iter()
        .any(|p| p.is_empty() || p.starts_with("--"))
    {
        eprintln!("{usage}");
        return Err(ExitCode::from(2));
    }
    let paths = [Path::new(first), Path::new(second)];
    // Reject links, FIFOs and oversized files before any expensive OCR; the
    // reader separately validates the descriptors and PNG limits when opening.
    if paths.iter().any(|p| {
        !p.symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 10 * 1024 * 1024)
    }) {
        eprintln!("Нужны два обычных локальных PNG до 10 МиБ каждый, без ссылок.");
        return Err(ExitCode::FAILURE);
    }
    Ok((paths, lang))
}

pub(super) fn run(args: &[String]) -> ExitCode {
    let (paths, lang) = match inputs(args, TUTORIAL_USAGE) {
        Ok(v) => v,
        Err(code) => return code,
    };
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

/// Only state classes are compared. Even two recognized frames are not proof
/// of a shared account, attempt, credited resources or a returned living squad.
pub(super) fn run_expedition(args: &[String]) -> ExitCode {
    use lap_field_guide::{reader::read_png_sized_focused, replay};
    let (paths, lang) = match inputs(args, EXPEDITION_USAGE) {
        Ok(v) => v,
        Err(code) => return code,
    };
    let pair = (|| {
        let ocr = default_provider(lang)?;
        Ok::<_, &'static str>([
            read_png_sized_focused(paths[0], &ocr, Focus::Expedition)?,
            read_png_sized_focused(paths[1], &ocr, Focus::Expedition)?,
        ])
    })();
    let [(a_size, a), (b_size, b)] = match pair {
        Ok(v) => v,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::FAILURE;
        }
    };
    let summary = replay::compare(a.as_slice(), b.as_slice(), a_size, b_size);
    let code = if a.is_some() && b.is_some() && a_size == b_size {
        0
    } else {
        3
    };
    println!("До: {}.\nПосле: {}.\n{}\nЭто сравнение двух локальных снимков, не подтверждение текущего результата. Ничего не нажато.",
        a.map_or("экран экспедиции не распознан", |f| f.scene),
        b.map_or("экран экспедиции не распознан", |f| f.scene), summary.message);
    ExitCode::from(code)
}
