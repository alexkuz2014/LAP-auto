//! An independent, read-only command. This path does not load bot settings,
//! create an emulator/controller, or submit clicks for the suggested target.
use lap_field_guide::reader::{default_provider, read_png_focused, Language};
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "Использование: lap-auto-linux --inspect-game-image FILE.png en|ru [grain|timber|herb|antitoxin|cloth|gearstone|iron|expedition|tutorial]";

pub(super) fn run(args: &[String]) -> ExitCode {
    let [path, lang, tail @ ..] = args else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let focus=match tail{
        []=>lap_field_guide::Focus::Any,
        [id]=>match lap_field_guide::Focus::from_id(id){Some(f)=>f,None=>{eprintln!("{USAGE}");return ExitCode::from(2)}},
        _=>{eprintln!("{USAGE}");return ExitCode::from(2)},
    };
    if path.is_empty() || path.starts_with("--") {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    let language = match lang.as_str() {
        "en" => Language::English,
        "ru" => Language::Russian,
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let path = Path::new(path);
    // Reject a FIFO before opening it; do not dump file paths or environment
    // values on failures. The shared reader validates dimensions and decoded bytes.
    if !path
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= 10 * 1024 * 1024)
    {
        eprintln!(
            "Не удалось открыть обычный локальный файл до 10 МиБ (не ссылку и не устройство)."
        );
        return ExitCode::from(1);
    }
    let result = default_provider(language).and_then(|provider| read_png_focused(path, &provider, focus));
    match result {
        Ok(Some(f)) => {
            println!("Экран: {}\n{}", f.scene, f.detail);
            if let Some(m) = f.measurement { println!("{}",m.display()); }
            if let Some(t) = f.target {
                println!(
                    "Найдена цель: {} (x={}, y={}, в пикселях исходного кадра).",
                    t.label, t.x, t.y
                );
            }
            println!("Это анализ одного кадра. Касаний не было.");
            ExitCode::SUCCESS
        }
        Ok(None) => {
            if focus == lap_field_guide::Focus::Tutorial {
                println!("Подсказка обучения не распознана. Это не означает, что обучение закончено. Касаний не было.");
            } else {
                println!("Экран не распознан. Касаний не было.");
            }
            ExitCode::from(3)
        }
        Err(msg) => {
            eprintln!("{msg}");
            ExitCode::from(1)
        }
    }
}
