//! English Covert Ops and Alliance screen signatures. See docs/gameplay/world.md.
//! No coordinates are stored as buttons; all proposals require an observed label.
use crate::{Finding, Frame, Target, Word};

const PERSONAL: &str = "Личные тайные операции";
const RECEIPT: &str = "Награды тайной операции";
const ALLIANCE_ASSIST: &str = "Помощь союзникам в тайных операциях";
const ALLIANCE_HUB: &str = "Меню альянса";

fn center(w: &Word) -> (u32, u32) {
    (w.x.saturating_add(w.w / 2), w.y.saturating_add(w.h / 2))
}
fn valid(f: &Frame<'_>, w: &Word) -> bool {
    w.w > 0
        && w.h > 0
        && w.x.checked_add(w.w).is_some_and(|x| x <= f.width)
        && w.y.checked_add(w.h).is_some_and(|y| y <= f.height)
}
fn norm(n: u32, length: u32) -> u32 {
    (u64::from(n) * 1000 / u64::from(length.max(1))) as u32
}
#[derive(Clone, Copy)]
struct Zone(u32, u32, u32, u32);
impl Zone {
    fn contains(self, f: &Frame<'_>, w: &Word) -> bool {
        let (x, y) = center(w);
        (self.0..=self.2).contains(&norm(x, f.width))
            && (self.1..=self.3).contains(&norm(y, f.height))
    }
}
fn named(w: &Word, label: &str) -> bool {
    w.text
        .trim_matches(|c: char| matches!(c, ':' | ';' | '.' | ' '))
        .eq_ignore_ascii_case(label)
}
fn word<'a>(f: &'a Frame<'_>, label: &str, z: Zone, confidence: f32) -> Option<&'a Word> {
    f.words
        .iter()
        .find(|w| valid(f, w) && w.confidence >= confidence && named(w, label) && z.contains(f, w))
}
fn on_row(a: &Word, b: &Word) -> bool {
    center(a).1.abs_diff(center(b).1) <= a.h.max(b.h)
}
fn adjacent(f: &Frame<'_>, a: &Word, b: &Word) -> bool {
    on_row(a, b)
        && center(a).0 < center(b).0
        && b.x.saturating_sub(a.x.saturating_add(a.w)) <= f.width / 18
}
fn phrase(f: &Frame<'_>, labels: &[&str], z: Zone, conf: f32) -> bool {
    let Some((head, tail)) = labels.split_first() else {
        return false;
    };
    f.words
        .iter()
        .filter(|w| valid(f, w) && w.confidence >= conf && named(w, head) && z.contains(f, w))
        .any(|first| {
            let mut previous = first;
            for label in tail {
                let Some(next) = f
                    .words
                    .iter()
                    .filter(|w| {
                        valid(f, w)
                            && w.confidence >= conf
                            && named(w, label)
                            && z.contains(f, w)
                            && adjacent(f, previous, w)
                    })
                    .min_by_key(|w| w.x)
                else {
                    return false;
                };
                previous = next;
            }
            true
        })
}

fn gold([r, g, b]: [u8; 3]) -> bool {
    r >= 160 && g >= 85 && i16::from(r) - i16::from(g) >= 20 && i16::from(g) - i16::from(b) >= 50
}
fn claim(f: &Frame<'_>, w: &Word) -> bool {
    if !valid(f, w) || !named(w, "Claim") || !(78.0..=100.0).contains(&w.confidence) {
        return false;
    }
    let (x, y) = center(w);
    let col = norm(x, f.width);
    if !((170..=370).contains(&col) || (620..=860).contains(&col))
        || !(455..=892).contains(&norm(y, f.height))
        || !(35..=175).contains(&norm(w.w, f.width))
        || !(7..=52).contains(&norm(w.h, f.height))
    {
        return false;
    }
    // Both sides of the actual text must be inside an orange reward control.
    // Blue Refresh/Help, greyed-out Claim and bare text on a card cannot match.
    let gap = (w.w / 8).max(2);
    let Some(left) = w.x.checked_sub(gap) else {
        return false;
    };
    let Some(right) = w.x.checked_add(w.w).and_then(|v| v.checked_add(gap)) else {
        return false;
    };
    if ![left, right].iter().all(|&sx| {
        [w.y + w.h / 4, y, w.y + w.h - w.h / 4]
            .iter()
            .filter(|&&sy| f.pixel(sx, sy).is_some_and(gold))
            .count()
            >= 2
    }) {
        return false;
    }
    // Rescue the Officer is the visually documented eligible card. A different
    // quest or a matching title elsewhere in the other column is not evidence.
    f.words
        .iter()
        .filter(|r| valid(f, r) && r.confidence >= 80.0 && named(r, "Rescue"))
        .any(|r| {
            let (rx, ry) = center(r);
            if rx.abs_diff(x) > f.width / 7
                || ry >= y
                || !(58..=170).contains(&norm(y - ry, f.height))
            {
                return false;
            }
            f.words.iter().any(|o| {
                let (ox, oy) = center(o);
                valid(f, o)
                    && named(o, "Officer")
                    && o.confidence >= 80.0
                    && ox.abs_diff(rx) <= f.width / 12
                    && oy >= ry
                    && oy < y
                    && oy - ry <= f.height / 16
            })
        })
}
fn result(scene: &'static str, detail: &'static str, target: Option<Target>) -> Option<Finding> {
    Some(Finding {
        measurement:None,
        scene,
        detail,
        target,
    })
}

// Launch point in Daily Tasks. Clicking the earned-reward card is a separate
// operation; opening this card alone never claims, refreshes or assists.
fn ops_navigation(f: &Frame<'_>) -> Option<Finding> {
    let title = Zone(0, 0, 690, 130);
    let account_clock = Zone(0, 50, 680, 220);
    if !phrase(f, &["Daily", "Tasks"], title, 82.0)
        || !phrase(f, &["Server", "Time"], account_clock, 80.0)
    {
        return None;
    }
    let card = Zone(0, 240, 575, 530);
    if !phrase(f, &["Black", "Ops"], card, 83.0)
        || !phrase(f, &["Daily", "Help"], card, 76.0)
        || !phrase(f, &["Daily", "Plunders"], card, 76.0)
        || !phrase(f, &["Today's", "Quests"], card, 76.0)
        || !phrase(f, &["Expedition", "Battle"], Zone(0, 440, 700, 780), 78.0)
    {
        return None;
    }
    // Modal/dialog vocabulary or missing English evidence → no target.
    let all = Zone(0, 0, 1000, 1000);
    if [
        "Buy",
        "Pay",
        "Purchase",
        "Confirm",
        "Cancel",
        "Google",
        "Password",
        "Checkout",
        "Diamond",
        "Diamonds",
        "Offer",
        "Offers",
        "Pack",
        "USD",
        "EUR",
        "Shop",
        "Continue",
        "Подтвердить",
        "Оплатить",
        "Купить",
        "Отмена",
    ]
    .iter()
    .any(|s| word(f, s, all, 40.0).is_some())
    {
        return None;
    }
    let h = word(f, "Black", card, 83.0)?;
    let next = word(f, "Ops", card, 83.0)?;
    if !adjacent(f, h, next) {
        return None;
    }
    let (x, y) = center(h);
    let purple = |p: Option<[u8; 3]>| {
        matches!(p,Some([r,g,b]) if (55..=174).contains(&r)
        && (22..=95).contains(&g) && (94..=205).contains(&b)
        && i16::from(b)-i16::from(r)>18 && i16::from(r)-i16::from(g)>32)
    };
    let left = h.x.checked_sub((f.width / 75).max(1))?;
    let right = next
        .x
        .checked_add(next.w)?
        .checked_add((f.width / 45).max(2))?;
    if ![left, right]
        .iter()
        .all(|&sx| [y, y + h.h / 4].iter().all(|&sy| purple(f.pixel(sx, sy))))
    {
        return None;
    }
    // A darkened overlay can still leave OCR words readable. Check that the
    // observed label itself remains bright rather than picking a fixed point.
    let mut bright = 0usize;
    for yy in h.y..h.y + h.h {
        for xx in h.x..h.x + h.w {
            if f.pixel(xx, yy)
                .is_some_and(|[r, g, b]| r >= 225 && g >= 225 && b >= 225)
            {
                bright += 1;
            }
        }
    }
    let area = u64::from(h.w) * u64::from(h.h);
    if (bright as u64) * 100 < area * 8 {
        return None;
    }
    result("Ежедневные дела: вход в тайные операции",
        "Найдена фиолетовая карточка Black Ops с отдельными счётчиками помощи, добычи и заданий. Это вход в меню, а не выдача наград.",
        Some(Target{x,y,label:"Открыть тайные операции"}))
}

pub fn inspect(f: &Frame<'_>) -> Option<Finding> {
    if f.width < 220 || f.height < 330 || f.width >= f.height || f.words.len() > 640 {
        return None;
    }
    if let Some(nav) = ops_navigation(f) {
        return Some(nav);
    }
    let top = Zone(0, 0, 1000, 225);
    let tabs = Zone(0, 240, 1000, 540);
    let receipt_row = Zone(0, 480, 1000, 785);
    if phrase(f, &["Covert", "Operation", "Report"], receipt_row, 78.0) {
        let loot = Zone(0, 170, 1000, 540);
        let labels = ["Antitoxin", "Gearstone", "Reward", "Supply", "Speedup"];
        if labels
            .iter()
            .filter(|s| word(f, s, loot, 80.0).is_some())
            .count()
            >= 2
        {
            return result(RECEIPT,"Открыта выдача наград. Это подтверждает экран получения, а не количество предметов.",None);
        }
    }
    if word(f, "Alliance", Zone(0, 0, 650, 160), 80.0).is_some()
        && word(f, "Record", Zone(0, 785, 420, 1000), 82.0).is_some()
        && word(f, "Applications", Zone(240, 785, 750, 1000), 82.0).is_some()
        && word(f, "Settings", Zone(570, 785, 1000, 1000), 82.0).is_some()
    {
        return result(
            ALLIANCE_HUB,
            "Распознано меню альянса; покупки, пожертвования и управление составом не запускаются.",
            None,
        );
    }
    if !phrase(f, &["Covert", "Ops", "Force"], top, 76.0)
        || !phrase(f, &["Treasure", "Digger"], top, 76.0)
    {
        return None;
    }
    if !phrase(
        f,
        &["Personal", "Quest"],
        Zone(0, tabs.1, 540, tabs.3),
        80.0,
    ) {
        return None;
    }
    // The inactive Personal tab is visible on the Alliance page as well.
    // Membership tab labels alone do not prove which page is selected.
    let assists = Zone(0, 165, 560, 436);
    let cards = Zone(0, 440, 1000, 950);
    if phrase(
        f,
        &["Alliance", "Members", "Quest"],
        Zone(490, 240, 1000, 540),
        70.0,
    ) && phrase(f, &["Daily", "Assist", "5/5"], assists, 60.0)
        && word(f, "Rescue", cards, 75.0).is_none()
    {
        return result(ALLIANCE_ASSIST,"Дневной лимит помощи уже исчерпан (5/5). Кнопки Help могут остаться видимыми; нажатий нет.",None);
    }
    // Ignore modals or plausible lookalikes, including our documented receipt.
    let all = Zone(0, 0, 1000, 1000);
    if [
        "Buy", "Purchase", "Confirm", "Cancel", "Google", "Password", "Obtained", "Report",
        "Checkout",
    ]
    .iter()
    .any(|s| word(f, s, all, 55.0).is_some())
    {
        return None;
    }
    if word(f, "Rescue", cards, 80.0).is_none() || word(f, "Officer", cards, 80.0).is_none() {
        return None;
    }
    let selected = f
        .words
        .iter()
        .filter(|w| claim(f, w))
        .min_by_key(|w| (w.y / f.height.div_ceil(45), w.x, w.y));
    let target = selected.map(|w| {
        let (x, y) = center(w);
        Target {
            x,
            y,
            label: "Забрать награду за личную операцию",
        }
    });
    if target.is_some() {
        result(PERSONAL,"Найдена оранжевая Claim в карточке выполненной Rescue the Officer. Соседняя Refresh расходует предмет и никогда не выбирается.",target)
    } else {
        result(
            PERSONAL,
            "Карточка личной операции распознана, но подходящей кнопки выдачи награды не видно.",
            None,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn t(s: &str, x: u32, y: u32, w: u32, h: u32) -> Word {
        Word {
            text: s.into(),
            x,
            y,
            w,
            h,
            confidence: 93.0,
        }
    }
    fn words() -> Vec<Word> {
        vec![
            t("Covert", 52, 26, 71, 17),
            t("Ops", 131, 26, 41, 22),
            t("Force", 181, 26, 59, 17),
            t("Treasure", 329, 28, 90, 16),
            t("Digger", 427, 28, 67, 20),
            t("Personal", 63, 355, 102, 20),
            t("Quest", 173, 356, 67, 22),
            t("Rescue", 101, 424, 63, 13),
            t("Officer", 101, 441, 59, 15),
            t("Claim", 120, 541, 59, 11),
        ]
    }
    fn panel(rgb: [u8; 3]) -> Vec<u8> {
        let mut b = vec![0; 557 * 909 * 4];
        for y in 524..562 {
            for x in 94..207 {
                let i = (y * 557 + x) * 4;
                b[i..i + 3].copy_from_slice(&rgb);
                b[i + 3] = 255;
            }
        }
        b
    }
    fn probe(ws: &[Word], b: &[u8]) -> Option<Finding> {
        inspect(&Frame {
            width: 557,
            height: 909,
            words: ws,
            rgba: b,
        })
    }
    #[test]
    fn own_reward_requires_card_control_and_gold_background() {
        let ws = words();
        let hit = probe(&ws, &panel([235, 165, 49])).unwrap().target.unwrap();
        assert_eq!((hit.x, hit.y), (149, 546));
        assert!(probe(&ws, &panel([67, 137, 231])).unwrap().target.is_none());
        let mut ws = ws;
        ws[7].x += 280;
        ws[8].x += 280;
        assert!(probe(&ws, &panel([235, 165, 49])).unwrap().target.is_none());
    }
    #[test]
    fn low_confidence_or_blocking_dialog_no_target() {
        let mut ws = words();
        ws[9].confidence = 41.0;
        assert!(probe(&ws, &panel([235, 165, 49])).unwrap().target.is_none());
        ws[9].confidence = 90.0;
        ws.push(t("Confirm", 155, 400, 60, 20));
        assert!(probe(&ws, &panel([235, 165, 49])).is_none());
    }
    #[test]
    fn standalone_claim_or_refresh_never_actionable() {
        assert!(probe(&[t("Claim", 120, 541, 59, 11)], &panel([235, 165, 49])).is_none());
        let mut ws = words();
        ws[9].text = "Refresh".into();
        assert!(probe(&ws, &panel([235, 165, 49])).unwrap().target.is_none());
    }
    #[test]
    fn exhausted_assists_even_when_help_remains_visible() {
        let mut ws = words();
        ws.truncate(7);
        ws.extend([
            t("Alliance", 284, 355, 83, 21),
            t("Members", 372, 355, 88, 20),
            t("Quest", 465, 355, 65, 21),
            t("Daily", 65, 299, 48, 20),
            t("Assist:", 120, 300, 55, 15),
            t("5/5", 188, 300, 30, 15),
            t("Help", 395, 521, 70, 20),
        ]);
        let hit = probe(&ws, &[]).unwrap();
        assert_eq!(hit.scene, ALLIANCE_ASSIST);
        assert!(hit.target.is_none());
        ws.iter_mut().find(|w| w.text == "5/5").unwrap().text = "3/5".into();
        assert!(probe(&ws, &[]).is_none());
    }
    #[test]
    fn receipt_requires_report_and_actual_reward_labels() {
        let mut ws = vec![
            t("Covert", 161, 552, 60, 13),
            t("Operation", 229, 552, 92, 17),
            t("Report", 330, 552, 61, 17),
            t("Antitoxin", 130, 328, 78, 13),
        ];
        assert!(probe(&ws, &[]).is_none());
        ws.push(t("Gearstone", 239, 329, 77, 12));
        let hit = probe(&ws, &[]).unwrap();
        assert_eq!(hit.scene, RECEIPT);
        assert!(hit.target.is_none());
    }

    #[test]
    fn menu_navigation_requires_live_card_and_excludes_payment_overlay() {
        let mut words = vec![
            t("Daily", 95, 16, 70, 23),
            t("Tasks", 175, 16, 74, 23),
            t("Server", 80, 94, 58, 14),
            t("Time", 148, 94, 50, 14),
            t("Black", 37, 319, 50, 16),
            t("Ops", 94, 319, 35, 16),
            t("Daily", 37, 355, 36, 14),
            t("Help:", 79, 355, 38, 14),
            t("Daily", 37, 376, 36, 14),
            t("Plunders:", 80, 376, 65, 14),
            t("Today's", 36, 399, 58, 14),
            t("Quests:", 100, 399, 54, 14),
            t("Expedition", 37, 540, 95, 20),
            t("Battle", 143, 540, 50, 20),
        ];
        let mut colors = vec![0; 557 * 909 * 4];
        for y in 304..350 {
            for x in 21..301 {
                let i = (y * 557 + x) * 4;
                colors[i..i + 4].copy_from_slice(&[107, 52, 139, 255]);
            }
        }
        for y in 319..332 {
            for x in 37..62 {
                let i = (y * 557 + x) * 4;
                colors[i..i + 4].copy_from_slice(&[245, 245, 245, 255]);
            }
        }
        assert_eq!(
            probe(&words, &colors).unwrap().target.unwrap().label,
            "Открыть тайные операции"
        );
        words.push(t("Buy", 210, 510, 62, 20));
        assert!(probe(&words, &colors).is_none());
        words.pop();
        assert!(probe(&words, &vec![0; 557 * 909 * 4]).is_none());
        words.remove(8);
        assert!(probe(&words, &colors).is_none());
    }
}
