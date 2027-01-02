//! One-shot, read-only remote scene inspection, for a single authorized owner.
//! Render only a closed vocabulary of scene labels. Screenshots, OCR text,
//! dimensions, coordinates, account names and system errors never leave this module.
use crate::{
    reader::{self, Language},
    Finding, Focus,
};
use lap_core::{BotExtension, Frame as Capture};
use std::collections::BTreeSet;
use std::io::Cursor;
use std::time::{Duration, Instant};

const HELP: &str = "/inspectgame [en|ru] [grain|timber|herb|antitoxin|cloth|gearstone|iron|expedition|tutorial] — один кадр скрытого Android. Примеры: /inspectgame ru tutorial или /inspectgame en tutorial — обучение; /inspectgame en expedition — экспедиции. Только для личного чата одного владельца. В ответе описание, не снимок; в игре ничего не нажимается.";
const UNKNOWN: &str = "Игровой экран не распознан. Ничего не нажато.";
const UNKNOWN_TUTORIAL: &str = "Подсказка обучения не распознана. Это не означает, что обучение закончено. Ничего не нажато.";
const FAILED: &str =
    "Распознавание недоступно. Проверьте скрытый Android и комплект OCR на компьютере.";
const DEADLINE: Duration = Duration::from_secs(35);

/// Uses only caller-supplied quantities or the private local simulator.
/// Never retains state or obtains a frame, account data, control handle or token.
pub struct ResourceTools;
impl BotExtension for ResourceTools {
    fn accepts(&self,name:&str)->bool{matches!(name,"/worldplan"|"/citydemo"|"/expedition")}
    fn help(&self)->Option<&str>{Some("/citydemo all|workshops|grain|timber|herb|antitoxin|cloth|gearstone — только локальный стенд. /worldplan — расчёт похода. /expedition caravan|covert|gather|thieves — стенд без Android. covert compare — ручная сверка результата; covert rank — сравнение введённых карточек.")}
    fn handle(&self,owner:i64,command:&str)->Option<String>{
        if owner<=0 || command.len()>512{return None;}
        let (cmd,args)=command.split_ascii_whitespace().collect::<Vec<_>>().split_first().map(|(h,t)|(*h,t.to_vec()))?;
        match cmd{
            "/expedition"=>Some(crate::expeditions::run(&args).unwrap_or_else(String::from)),
            "/worldplan"=>Some(crate::world_command::run(&args).unwrap_or_else(str::to_owned)),
            "/citydemo"=>{use crate::city_stock_sim as stock;
                let reports=match args.as_slice(){
                    ["all"]=>stock::run_all(),
                    ["workshops"]=>stock::run_workshops(),
                    [key] if stock::Resource::from_id(key).is_some()=>vec![stock::run_demo(stock::Resource::from_id(key).unwrap())],
                    _=>return Some("/citydemo all|workshops|grain|timber|herb|antitoxin|cloth|gearstone — стенд, без игрового аккаунта.".to_owned()),
                };
                Some(reports.iter().map(|r|r.summary_ru()).collect::<Vec<_>>().join("\n"))
            }
            _=>None,
        }
    }
}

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
        analyze: impl FnOnce(Capture, Language, Focus) -> String,
    ) -> bool {
        if command.split_ascii_whitespace().next() != Some("/inspectgame") {
            return false;
        }
        if self.owner != owner || !(self.current)() {
            return true;
        }
        let started = Instant::now();
        let words:Vec<&str>=command.split_ascii_whitespace().collect();
        let selection=match words.as_slice(){
            ["/inspectgame"]=>Some((Language::English,Focus::Any)),
            ["/inspectgame",l,tail @ ..]=> {
                let lang=match *l{"en"=>Some(Language::English),"ru"=>Some(Language::Russian),_=>None};
                let focus=match *tail{[]=>Some(Focus::Any),[id]=>Focus::from_id(id),_=>None};
                lang.zip(focus)
            }
            _=>None,
        };
        let reply=if let Some((lang,focus))=selection{
            match (self.capture)(){
                Some(f) if (self.current)() && started.elapsed()<DEADLINE=>analyze(f,lang,focus),
                Some(_)=>return true,
                None=>FAILED.into(),
            }
        }else{HELP.into()}; // invalid arguments are never echoed or captured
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
        self.dispatch(owner, command, deliver, |frame, lang, focus| {
            analyze(frame, lang, focus, || (self.current)())
        })
    }
}
fn analyze(frame: Capture, lang: Language, focus: Focus, current: impl Fn() -> bool) -> String {
    // During a slow OCR job, don't start another pass after the owner has
    // revoked capture or switched sessions. Dispatch also rechecks delivery.
    if !current() { return FAILED.into(); }
    let Some(img) = decode(frame) else {
        return FAILED.into();
    };
    let Ok(provider) = reader::default_provider(lang) else {
        return FAILED.into();
    };
    match reader::read_focused_while(img.width(), img.height(), img.as_raw(), &provider,focus,current) {
        Ok(None) if focus == Focus::Tutorial => UNKNOWN_TUTORIAL.into(),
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
    // Never echo even a tutorial-prefixed string. Both strings come from an
    // exact enum variant; an action hint is neither a tap nor a completion.
    if let Some(stage) = crate::tutorial::stage_of(&f) {
        return format!("{}. {} Ничего не нажато.", stage.label_ru(), stage.guidance_ru());
    }
    // A leader card or archived group report is not a current solo battle.
    // Send no raw text, measurements, names, targets or action suggestions.
    if matches!(f.scene, "Главарь воров: карточка штурма" | "Почта: отчёт о бое с главарём воров") {
        if f.measurement.is_some() || f.target.is_some() { return UNKNOWN.into(); }
        return if f.scene == "Главарь воров: карточка штурма" {
            "Открыта карточка главаря воров с предложением штурма. Результат боя и получение добычи не подтверждены. Ничего не нажато."
        } else {
            "В почте открыт отчёт о групповом бое с главарём воров. Он не подтверждает исход текущего одиночного боя или состояние вашего отряда. Ничего не нажато."
        }.into();
    }
    let scene = match f.scene {
        "Караваны: история атак" => "Архив атак на караваны",
        "Караван: карточка груза" => "Карточка груза каравана",
        "Поиск вора: обзор события" => "Поиск вора: обзор события",
        "Мировой сбор · карточка точки" => "Карточка ресурсной точки",
        "Чужие караваны: список" => "Список чужих караванов",
        "Карта королевства: добыча тайной операции" => "Карта добычи тайных операций",
        "Тайная операция: фрагмент карточки добычи" => "Карточка предлагаемой добычи тайной операции (без результата)",
        "Охота на воров: экран поиска" => "Охота на воров: экран поиска",
        "Ежедневные задания" => "Ежедневные задания",
        "Ледниковая эпоха: железная руда в мастерских" => "Сезонные железные мастерские",
        "Город · зерно" => "Зерно на ферме",
        "Мастерская снаряжения · ткань" => "Ткань среди материалов синтеза",
        "Тайная операция · камни снаряжения" => "Камни снаряжения в наградах операции",
        "Город · запас травы" => "Запас травы на верхней панели",
        "Город · противоядие" => "Противоядие в мастерской",
        "Цветник · производство травы" => "Производство трав в цветнике",
        "Город: несколько видов продукции" => "Город: несколько видов продукции",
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
    fn rally_card_and_mail_are_fixed_distinct_owner_summaries() {
        let card = Finding {scene:"Главарь воров: карточка штурма",detail:"PRIVATE-LABEL",target:None,measurement:None};
        let mail = Finding {scene:"Почта: отчёт о бое с главарём воров",..card};
        let offer = safe_label(Some(card));
        let report = safe_label(Some(mail));
        assert!(offer.contains("предложением штурма") && report.contains("почте открыт отчёт"));
        for text in [offer, report] {
            assert!(text.ends_with("Ничего не нажато.") && !text.contains("PRIVATE"));
        }
        let target = crate::Target { x: 10, y: 25, label: "PRIVATE-TARGET" };
        assert_eq!(safe_label(Some(Finding { target: Some(target), ..mail })), UNKNOWN);
        assert_eq!(safe_label(Some(Finding { measurement: Some(crate::Measurement::CovertMapKingdom(23)), ..card })), UNKNOWN);
    }

    #[test]
    fn published_resource_tools_are_local_include_all_stocks_and_never_echo_errors(){
        let tools=ResourceTools;
        assert!(tools.accepts("/expedition"));
        assert!(tools.handle(1,"/expedition thieves pending 3").unwrap().starts_with("Локальный стенд"));
        assert!(tools.handle(0,"/expedition caravan").is_none());
        let comparison=tools.handle(1,"/expedition covert compare 244 243/243/17/allowed/other/5/1/fresh/new/ready 243/243/17/4/fresh/receipt:gearstone:20").unwrap();
        assert!(comparison.starts_with("Сверка записей пользователя") && comparison.contains("Указанная добыча"));
        let rank=tools.handle(1,"/expedition covert rank 244 gearstone 243/243/17/allowed/other/5/1/fresh/new/ready/gearstone:20").unwrap();
        assert!(rank.starts_with("Сверка карточек") && rank.contains("операция #17"));
        assert!(tools.handle(0,"/expedition covert compare").is_none());
        assert!(!tools.handle(1,"/expedition covert compare PRIVATE").unwrap().contains("PRIVATE"));
        let s=tools.handle(1,"/citydemo all").unwrap();
        for r in ["Зерно","Древесина","Травы"]{assert!(s.contains(r));}
        assert!(tools.handle(1,"/worldplan herb 100 200 60 50 free idle").unwrap().contains("50"));
        assert!(!tools.handle(1,"/worldplan PRIVATE").unwrap().contains("PRIVATE"));
        assert!(tools.handle(0,"/citydemo all").is_none());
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
    fn exact_owner_resource_filter_and_no_capture_on_invalid_request(){
        let m=InspectGame::new(&BTreeSet::from([11]),||Some(frame()),||true,|cb|cb()).unwrap();
        let mut reply=String::new();
        assert!(m.dispatch(11,"/inspectgame ru herb",&mut |s|reply=s.to_owned(),|_,l,k|{
            assert_eq!(l,Language::Russian);assert_eq!(k,Focus::Herb);"ok".into()
        }));
        assert_eq!(reply,"ok");
        let m=InspectGame::new(&BTreeSet::from([11]),||panic!("invalid request captured"),||true,|cb|cb()).unwrap();
        assert!(m.with_reply(11,"/inspectgame ru anything",&mut |s|assert_eq!(s,HELP)));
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
        assert!(m.dispatch(3, "/inspectgame", &mut |_| panic!(), |_, _, _| panic!()));
        flag.store(true, Ordering::SeqCst);
        let active = flag.clone();
        let m = InspectGame::new(
            &BTreeSet::from([3]),
            || Some(frame()),
            move || active.load(Ordering::SeqCst),
            |_| panic!(),
        )
        .unwrap();
        assert!(m.dispatch(3, "/inspectgame", &mut |_| panic!(), |_, _, _| {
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
            |_, l, focus| {
                assert_eq!(focus,Focus::Any);
                assert!(matches!(l, Language::Russian));
                "ok".into()
            }
        ));
        assert_eq!(count, 1);
    }
    #[test]
    fn unknown_label_and_ocr_data_cannot_leave() {
        let f = Finding {
            measurement:None,
            scene: "private email",
            detail: "OTHER SECRET",
            target: Some(crate::Target {
                x: 143,
                y: 342,
                label: "OTP 12345",
            }),
        };
        assert_eq!(safe_label(Some(f)), UNKNOWN);
        // Similar-looking private data must never become outgoing guidance.
        assert_eq!(
            safe_label(Some(Finding { scene: "Обучение · OTP 12345", ..f })),
            UNKNOWN,
        );
        let out = safe_label(Some(Finding {
            measurement:Some(crate::Measurement::HerbHourly(984321)),
            scene: "Ежедневные задания",
            ..f
        }));
        for secret in ["OTHER SECRET", "OTP", "143", "342", "12345", "984321"] {
            assert!(!out.contains(secret));
        }
        assert!(out.contains("подходящая кнопка"));
        assert!(decode(frame()).is_none());
    }
}
