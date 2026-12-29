//! One-shot, read-only remote scene inspection, for a single authorized owner.
//! Render only a closed vocabulary of scene labels. Screenshots, OCR text,
//! dimensions, coordinates, account names and system errors never leave this module.
use crate::{
    reader::{self, Language},
    Finding,
};
use lap_core::{BotExtension, Frame as Capture};
use std::collections::BTreeSet;
use std::io::Cursor;
use std::time::{Duration, Instant};

const HELP:&str="/inspectgame [en|ru] — один раз распознать экран скрытого Android. В Telegram придёт только название известного экрана и наличие подходящей кнопки. Нажатий и отправки снимка нет.";
const UNKNOWN: &str = "Игровой экран не распознан. Ничего не нажато.";
const FAILED: &str =
    "Распознавание недоступно. Проверьте скрытый Android и комплект OCR на компьютере.";
const DEADLINE: Duration = Duration::from_secs(35);

/// Capture and delivery must pin the same owned hidden session. `current`
/// is checked before starting work, then again before AND inside `lease`.
/// The lease closure must execute synchronously only while that same session
/// may deliver a response; a revoked/shutting-down session drops it silently.
pub struct InspectGame {
    owner: i64,
    capture: Box<dyn Fn() -> Option<Capture> + Send + Sync>,
    current: Box<dyn Fn() -> bool + Send + Sync>,
    lease: Box<dyn Fn(&mut dyn FnMut()) + Send + Sync>,
}
impl InspectGame {
    pub fn new<C, V, L>(ids: &BTreeSet<i64>, capture: C, current: V, lease: L) -> Option<Self>
    where
        C: Fn() -> Option<Capture> + Send + Sync + 'static,
        V: Fn() -> bool + Send + Sync + 'static,
        L: Fn(&mut dyn FnMut()) + Send + Sync + 'static,
    {
        let owner = *ids.first()?;
        (ids.len() == 1 && owner > 0).then(|| Self {
            owner,
            capture: Box::new(capture),
            current: Box::new(current),
            lease: Box::new(lease),
        })
    }
    fn dispatch(
        &self,
        owner: i64,
        command: &str,
        deliver: &mut dyn FnMut(&str),
        analyze: impl FnOnce(Capture, Language) -> String,
    ) -> bool {
        if command.split_ascii_whitespace().next() != Some("/inspectgame") {
            return false;
        }
        if self.owner != owner || !(self.current)() {
            return true;
        }
        let started = Instant::now();
        let reply = match command {
            "/inspectgame" | "/inspectgame en" | "/inspectgame ru" => {
                let lang = if command == "/inspectgame ru" {
                    Language::Russian
                } else {
                    Language::English
                };
                match (self.capture)() {
                    Some(f) if (self.current)() && started.elapsed() < DEADLINE => analyze(f, lang),
                    Some(_) => return true,
                    None => FAILED.into(),
                }
            }
            _ => HELP.into(), // no capture and never echo untrusted args
        };
        if !(self.current)() || started.elapsed() >= DEADLINE {
            return true;
        }
        let mut once = false;
        (self.lease)(&mut || {
            if !once && (self.current)() && started.elapsed() < DEADLINE {
                once = true;
                deliver(&reply);
            }
        });
        true
    }
}
impl BotExtension for InspectGame {
    fn accepts(&self, name: &str) -> bool {
        name == "/inspectgame"
    }
    fn help(&self) -> Option<&str> {
        Some(HELP)
    }
    // No API may extract a screen-derived String without holding a delivery lease.
    fn handle(&self, _: i64, _: &str) -> Option<String> {
        None
    }
    fn with_reply(&self, owner: i64, command: &str, deliver: &mut dyn FnMut(&str)) -> bool {
        self.dispatch(owner, command, deliver, analyze)
    }
}
fn analyze(frame: Capture, lang: Language) -> String {
    let Some(img) = decode(frame) else {
        return FAILED.into();
    };
    let Ok(provider) = reader::default_provider(lang) else {
        return FAILED.into();
    };
    match reader::read(img.width(), img.height(), img.as_raw(), &provider) {
        Ok(finding) => safe_label(finding),
        Err(_) => FAILED.into(),
    }
}
fn decode(frame: Capture) -> Option<image::RgbaImage> {
    let bytes = &frame.png;
    if bytes.len() < 24
        || bytes.len() > 10 * 1024 * 1024
        || !bytes.starts_with(b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR")
    {
        return None;
    }
    let w = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    if (w, h) != (frame.width, frame.height)
        || !(120..=4096).contains(&w)
        || !(120..=4096).contains(&h)
        || u64::from(w) * u64::from(h) > 8 * 1024 * 1024
    {
        return None;
    }
    let mut dec = image::ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(w);
    limits.max_image_height = Some(h);
    limits.max_alloc = Some(80 * 1024 * 1024);
    dec.limits(limits);
    let img = dec.decode().ok()?.to_rgba8();
    (img.dimensions() == (w, h)).then_some(img)
}
fn safe_label(finding: Option<Finding>) -> String {
    let Some(f) = finding else {
        return UNKNOWN.into();
    };
    // Exhaustive explicit outbound allowlist: even a future local recognizer
    // accidentally carrying user/OCR data can't send it in scene, detail, label.
    let scene = match f.scene {
        "Ежедневные задания" => "Ежедневные задания",
        "Город · древесина" => "Древесина в городе",
        "Возможные запасы древесины" => "Возможные запасы древесины",
        "Улучшение святилища" => "Улучшение святилища",
        "Новые здания святилища" => "Новые здания святилища",
        "Город: производственный квартал" => "Производственный квартал",
        "Личные тайные операции" => "Личные тайные операции",
        "Награды тайной операции" => "Награды тайной операции",
        "Помощь союзникам в тайных операциях" => {
            "Помощь союзникам в тайных операциях"
        }
        "Меню альянса" => "Меню альянса",
        "Ежедневные дела: вход в тайные операции" => "Раздел тайных операций",
        "Резиденция: коллекция выживших" => "Коллекция выживших",
        "Резиденция: назначения выживших" => "Назначения выживших",
        "Полигон: тренировка" => "Тренировка на полигоне",
        "Выжившие распределены" => "Выжившие распределены",
        _ => return UNKNOWN.into(),
    };
    let status = if f.target.is_some() {
        "Обнаружена подходящая кнопка."
    } else {
        "Подходящей кнопки не подтверждено."
    };
    format!("{scene}. {status} Ничего не нажато.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    };
    fn frame() -> Capture {
        Capture {
            width: 128,
            height: 256,
            png: vec![],
        }
    }
    #[test]
    fn exactly_one_positive_owner_and_no_passthrough() {
        for ids in [
            BTreeSet::new(),
            BTreeSet::from([3, 5]),
            BTreeSet::from([-3]),
        ] {
            assert!(InspectGame::new(&ids, || Some(frame()), || true, |cb| cb()).is_none());
        }
        let m = InspectGame::new(
            &BTreeSet::from([3]),
            || panic!("no capture"),
            || true,
            |cb| cb(),
        )
        .unwrap();
        assert!(m.handle(3, "/inspectgame").is_none());
        let mut out = vec![];
        assert!(m.with_reply(1, "/inspectgame", &mut |s| out.push(s.to_string())));
        assert!(out.is_empty());
        assert!(
            m.with_reply(3, "/inspectgame my-private-string", &mut |s| out
                .push(s.to_string()))
        );
        assert_eq!(out, [HELP]);
        assert!(!m.with_reply(3, "/tap 1 1", &mut |_| panic!()));
    }
    #[test]
    fn revoked_during_capture_or_analysis_is_silent() {
        let flag = Arc::new(AtomicBool::new(true));
        let active = flag.clone();
        let on_capture = flag.clone();
        let m = InspectGame::new(
            &BTreeSet::from([3]),
            move || {
                on_capture.store(false, Ordering::SeqCst);
                Some(frame())
            },
            move || active.load(Ordering::SeqCst),
            |_| panic!(),
        )
        .unwrap();
        assert!(m.dispatch(3, "/inspectgame", &mut |_| panic!(), |_, _| panic!()));
        flag.store(true, Ordering::SeqCst);
        let active = flag.clone();
        let m = InspectGame::new(
            &BTreeSet::from([3]),
            || Some(frame()),
            move || active.load(Ordering::SeqCst),
            |_| panic!(),
        )
        .unwrap();
        assert!(m.dispatch(3, "/inspectgame", &mut |_| panic!(), |_, _| {
            flag.store(false, Ordering::SeqCst);
            "discard".into()
        }));
    }
    #[test]
    fn delivery_occurs_once_inside_live_lease_and_language_is_exact() {
        let depth = Arc::new(AtomicUsize::new(0));
        let d = depth.clone();
        let m = InspectGame::new(
            &BTreeSet::from([3]),
            || Some(frame()),
            || true,
            move |cb| {
                d.store(1, Ordering::SeqCst);
                cb();
                cb();
                d.store(0, Ordering::SeqCst)
            },
        )
        .unwrap();
        let mut count = 0;
        assert!(m.dispatch(
            3,
            "/inspectgame ru",
            &mut |s| {
                assert_eq!(depth.load(Ordering::SeqCst), 1);
                assert_eq!(s, "ok");
                count += 1
            },
            |_, l| {
                assert!(matches!(l, Language::Russian));
                "ok".into()
            }
        ));
        assert_eq!(count, 1);
    }
    #[test]
    fn unknown_label_and_ocr_data_cannot_leave() {
        let f = Finding {
            scene: "private email",
            detail: "OTHER SECRET",
            target: Some(crate::Target {
                x: 143,
                y: 342,
                label: "OTP 12345",
            }),
        };
        assert_eq!(safe_label(Some(f)), UNKNOWN);
        let out = safe_label(Some(Finding {
            scene: "Ежедневные задания",
            ..f
        }));
        for secret in ["OTHER SECRET", "OTP", "143", "342", "12345"] {
            assert!(!out.contains(secret));
        }
        assert!(out.contains("подходящая кнопка"));
        assert!(decode(frame()).is_none());
    }
}
