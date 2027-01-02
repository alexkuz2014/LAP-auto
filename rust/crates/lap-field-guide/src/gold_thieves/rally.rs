//! Observations, never encounter receipts: the map card may have an unrelated
//! "Gold Thief defeated" toast; a report in Mail may refer to a past group.
use crate::{Finding, Frame, Word};

use super::{RALLY_CARD_SCENE, RALLY_MAIL_SCENE};
const WAVE: &str = "Охота на воров: экран поиска";

// Percentages denote word centres in the full portrait frame. Require a
// phrase to stay on one row; a header word cannot borrow its neighbour from
// a toast or from a participant's name several rows away.
fn phrase(f: &Frame<'_>, region: [u32; 4], parts: &[&str]) -> bool {
    let Some((head, tail)) = parts.split_first() else {
        return false;
    };
    let [left, right, top, bottom] = region;
    let eligible = |w: &Word, text: &str| {
        let x = 100 * (w.x + w.w / 2);
        let y = 100 * (w.y + w.h / 2);
        w.confidence >= 80.0
            && left * f.width <= x
            && x <= right * f.width
            && top * f.height <= y
            && y <= bottom * f.height
            && w.text.trim_matches(|c: char| !c.is_alphanumeric()).eq(text)
    };
    f.words.iter().filter(|w| eligible(w, head)).any(|first| {
        let mut last = first;
        for part in tail {
            let end = last.x + last.w;
            let next = f
                .words
                .iter()
                .filter(|w| {
                    eligible(w, part)
                        && w.x > last.x
                        && w.x.abs_diff(end) <= f.width / 22
                        && (w.y + w.h / 2).abs_diff(first.y + first.h / 2) <= f.height / 70
                })
                .min_by_key(|w| w.x);
            let Some(word) = next else { return false };
            last = word;
        }
        true
    })
}

// A small fixed sample inside UI panels, not an image/template fingerprint.
// It prevents matching the same text in chat, captions or an unrelated list.
fn patch(f: &Frame<'_>, area: [u32; 4], matches: impl Fn(u16, u16, u16) -> bool) -> bool {
    let [l, r, t, b] = area;
    let mut hits = 0;
    for i in 1..=5 {
        for j in 1..=5 {
            let x = f.width * (6 * l + (r - l) * i) / 600;
            let y = f.height * (6 * t + (b - t) * j) / 600;
            if f.pixel(x, y)
                .is_some_and(|[r, g, b]| matches(r.into(), g.into(), b.into()))
            {
                hits += 1;
            }
        }
    }
    hits >= 12
}

pub(super) fn inspect(f: &Frame<'_>) -> Option<Finding> {
    if f.height <= f.width {
        return None;
    }
    let p = |area, words: &[&str]| phrase(f, area, words);
    let card = p([13, 68, 5, 14], &["Главарь", "воров"])
        && p([13, 72, 10, 19], &["инициатору", "штурма"])
        && p([13, 68, 22, 32], &["Награда", "искателю"])
        && patch(f, [35, 75, 37, 44], |r, g, b| {
            r >= 150 && r <= g && g <= b && b - r <= 65
        })
        && patch(f, [20, 80, 74, 87], |r, g, b| g >= r + 10 && g >= b + 12);
    let mail = p([6, 48, 0, 8], &["Почта"])
        && p([50, 99, 21, 32], &["Главарь", "воров"])
        && p([32, 68, 27, 37], &["Добыча"])
        && p([2, 44, 92, 100], &["закладки"])
        && (p([34, 68, 92, 100], &["Удалить"]) || p([56, 98, 92, 100], &["Поделиться"]))
        && patch(f, [5, 45, 14, 24], |r, g, b| b > r + 15 && g > r + 4)
        && patch(f, [55, 95, 14, 24], |r, g, b| r > b + 12 && r > g + 8);
    let wave = p([5, 61, 11, 22], &["Поиск", "вора"])
        && p([4, 53, 71, 85], &["Мое", "открытие"])
        && p([0, 72, 82, 91], &["Следующая", "волна", "золотого", "вора"])
        && [[12, 42, 92, 96], [58, 88, 92, 96]]
            .iter()
            .all(|area| patch(f, *area, |r, g, b| b > r + 40 && b > g + 15));
    let (scene, detail) = match (card, mail, wave) {
        (true, false, false) => (RALLY_CARD_SCENE,
            "Открыта карта главаря с наградами инициатору штурма и искателю. Это не одиночный золотой вор; начало или результат боя не подтверждены."),
        (false, true, false) => (RALLY_MAIL_SCENE,
            "Открыт почтовый отчёт о групповом бое. Он не подтверждает результат текущей одиночной охоты, гибель выбранного отряда или новое зачисление добычи."),
        (false, false, true) => (WAVE,
            "Видно время появления следующей волны. Оно не подтверждает окончание боя, получение добычи или гибель отряда."),
        _ => return None,
    };
    Some(Finding {
        scene,
        detail,
        target: None,
        measurement: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const W: u32 = 400;
    const H: u32 = 714;
    fn word(s: &str, x: u32, y: u32, w: u32) -> Word {
        Word {
            text: s.into(),
            x,
            y,
            w,
            h: 11,
            confidence: 95.0,
        }
    }
    fn map_words() -> Vec<Word> {
        vec![
            word("Золотой", 150, 30, 70),
            word("вор", 225, 32, 28),
            word("повержен!", 256, 32, 72),
            word("Главарь", 68, 55, 61),
            word("воров", 140, 55, 51),
            word("инициатору", 125, 95, 76),
            word("штурма", 206, 95, 50),
            word("Награда", 70, 180, 48),
            word("искателю", 126, 180, 56),
        ]
    }
    fn mail_words() -> Vec<Word> {
        vec![
            word("Почта", 76, 6, 56),
            word("Главарь", 235, 190, 53),
            word("воров", 291, 193, 35),
            word("Добыча", 170, 223, 56),
            word("закладки", 76, 683, 60),
            word("Удалить", 172, 683, 54),
            word("Поделиться", 254, 683, 69),
        ]
    }
    fn colour(area: [u32; 4], rgba: &mut [u8], color: [u8; 3]) {
        let [l, r, t, b] = area;
        for y in t * H / 100..b * H / 100 {
            for x in l * W / 100..r * W / 100 {
                let idx = ((y * W + x) * 4) as usize;
                rgba[idx..idx + 3].copy_from_slice(&color);
            }
        }
    }
    fn canvas() -> Vec<u8> {
        let mut b = vec![255; (W * H * 4) as usize];
        colour([35, 75, 37, 44], &mut b, [192, 204, 217]);
        colour([20, 80, 74, 87], &mut b, [92, 128, 80]);
        colour([5, 45, 14, 24], &mut b, [90, 122, 168]);
        colour([55, 95, 14, 24], &mut b, [209, 130, 140]);
        b
    }
    fn scene(b: &[u8], w: &[Word]) -> Option<Finding> {
        super::super::inspect(&Frame {
            width: W,
            height: H,
            rgba: b,
            words: w,
        })
    }

    #[test]
    fn map_offer_with_other_victory_toast_yields_no_encounter_receipt() {
        let b = canvas();
        let mut w = map_words();
        let r = scene(&b, &w).unwrap();
        assert_eq!(
            (r.scene, r.target, r.measurement),
            (RALLY_CARD_SCENE, None, None)
        );
        // No jump to the solo encounter even when that is all the toast says.
        assert_eq!(scene(&b, &w[..3]), None);
        w[3].confidence = 62.0;
        assert_eq!(scene(&b, &w), None);
    }
    #[test]
    fn mail_needs_target_loot_and_complementary_footer_anchors() {
        let b = canvas();
        let base = mail_words();
        let r = scene(&b, &base).unwrap();
        assert_eq!(
            (r.scene, r.target, r.measurement),
            (RALLY_MAIL_SCENE, None, None)
        );
        for drop in ["Почта", "Главарь", "Добыча", "закладки"] {
            let mut w = base.clone();
            w.retain(|v| v.text != drop);
            assert_eq!(scene(&b, &w), None);
        }
        let mut w = base.clone();
        w[2].y += 36;
        assert_eq!(scene(&b, &w), None);
        assert_eq!(scene(&vec![255; b.len()], &base), None);
    }
    #[test]
    fn mixed_card_and_mail_or_misplaced_words_do_not_select_a_side() {
        let b = canvas();
        let mut w = mail_words();
        w.extend(map_words());
        assert_eq!(scene(&b, &w), None);
        let mut w = map_words();
        w[5].y += 40;
        assert_eq!(scene(&b, &w), None);
    }
}
