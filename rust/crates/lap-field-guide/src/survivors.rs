//! Recognition of the Russian Residence dispatch screen and English training panel.
//! Copyrighted game captures are not distributed. Observations: docs/gameplay/survivors.md.
use crate::{Finding, Frame, Target, Word};

pub const DISPATCH_LABEL: &str = "Быстрая отправка";
pub const DISPATCH_RECEIPT: &str = "Выжившие распределены";

fn tokens(s: &str) -> String {
    s.trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
}
fn at(f: &Frame<'_>, w: &Word, min: f32, area: (u32, u32, u32, u32)) -> bool {
    if !w.confidence.is_finite()
        || !(min..=100.0).contains(&w.confidence)
        || w.w == 0
        || w.h == 0
        || w.x.checked_add(w.w).is_none_or(|x| x > f.width)
        || w.y.checked_add(w.h).is_none_or(|y| y > f.height)
    {
        return false;
    }
    let cx = u64::from(w.x + w.w / 2) * 1000 / u64::from(f.width);
    let cy = u64::from(w.y + w.h / 2) * 1000 / u64::from(f.height);
    (u64::from(area.0)..=u64::from(area.2)).contains(&cx)
        && (u64::from(area.1)..=u64::from(area.3)).contains(&cy)
}
fn has(f: &Frame<'_>, s: &str, min: f32, area: (u32, u32, u32, u32)) -> bool {
    f.words
        .iter()
        .any(|w| at(f, w, min, area) && tokens(&w.text) == s)
}
fn blocked(f: &Frame<'_>) -> bool {
    f.words.iter().any(|w| {
        let s = tokens(&w.text);
        // Any exact commercial/confirmation label blocks even at low confidence.
        w.text.chars().any(|c| "$€£₽".contains(c))
            || matches!(
                s.as_str(),
                "купить"
                    | "купите"
                    | "магазин"
                    | "оплатить"
                    | "стоимость"
                    | "кристаллы"
                    | "алмазы"
                    | "подтвердить"
                    | "покупка"
                    | "гарантия"
                    | "быстрое"
                    | "ускорить"
                    | "потратить"
                    | "buy"
                    | "shop"
                    | "purchase"
                    | "confirm"
                    | "diamonds"
                    | "price"
                    | "unlock"
            )
    })
}
fn blue(f: &Frame<'_>, x: u32, y: u32) -> bool {
    f.pixel(x, y).is_some_and(|[r, g, b]| {
        b > 145 && g > 92 && b.saturating_sub(g) > 35 && g.saturating_sub(r) > 30
    })
}
// At least two vertically separated building rows with a dispatch count,
// not a title word in chat or another screen's "send" button.
fn assignment_rows(f: &Frame<'_>) -> bool {
    let mut rows: Vec<u32> = Vec::new();
    for w in f.words {
        if !at(f, w, 72.0, (500, 120, 930, 900)) || tokens(&w.text) != "отправлено" {
            continue;
        }
        let cy = w.y + w.h / 2;
        let paired = f.words.iter().any(|v| {
            if !at(f, v, 72.0, (770, 120, 991, 900))
                || v.x <= w.x
                || (v.y + v.h / 2).abs_diff(cy) > f.height / 55
            {
                return false;
            }
            let cleaned = v
                .text
                .trim_matches(|c: char| !(c.is_ascii_digit() || c == '/'));
            let Some((a, b)) = cleaned.split_once('/') else {
                return false;
            };
            let (Ok(a), Ok(b)) = (a.parse::<u8>(), b.parse::<u8>()) else {
                return false;
            };
            b > 0 && a <= b
        });
        if paired && rows.iter().all(|y| y.abs_diff(cy) > f.height / 12) {
            rows.push(cy);
        }
    }
    rows.len() >= 2
}
fn button(f: &Frame<'_>) -> Option<Target> {
    let find = |s: &str, min| -> Option<&Word> {
        let mut words = f
            .words
            .iter()
            .filter(|w| at(f, w, min, (275, 875, 725, 997)) && tokens(&w.text) == s);
        let first = words.next()?;
        words.next().is_none().then_some(first)
    };
    let a = find("быстрая", 80.)?;
    let b = find("отправка", 78.)?;
    let (ax, ay) = (a.x + a.w / 2, a.y + a.h / 2);
    let (bx, by) = (b.x + b.w / 2, b.y + b.h / 2);
    if by <= ay || by - ay > f.height / 18 || ax.abs_diff(bx) > f.width / 20 {
        return None;
    }
    let x = ((u64::from(ax) + u64::from(bx)) / 2) as u32;
    let y = ((u64::from(ay) + u64::from(by)) / 2) as u32;
    let dx = (a.w.max(b.w) / 2).checked_add(f.width / 40)?;
    // Both sides of the actual label (not fixed portrait coordinates) must be blue.
    for px in [x.checked_sub(dx)?, x.checked_add(dx)?] {
        if !blue(f, px, ay) || !blue(f, px, by) {
            return None;
        }
    }
    Some(Target {
        x,
        y,
        label: DISPATCH_LABEL,
    })
}
fn dispatch(f: &Frame<'_>) -> Option<Finding> {
    if f.height <= f.width
        || u64::from(f.width) * 100 < u64::from(f.height) * 40
        || u64::from(f.width) * 100 > u64::from(f.height) * 68
    {
        return None;
    }
    if !has(f, "отправить", 60., (600, 32, 985, 155))
        || !has(f, "обзор", 58., (10, 32, 375, 155))
        || !assignment_rows(f)
    {
        return None;
    }
    // Require independently located building labels at different rows.
    let mut seen: Vec<u32> = Vec::new();
    for w in f.words {
        if at(f, w, 68., (10, 120, 525, 900))
            && matches!(
                tokens(&w.text).as_str(),
                "лаборатория" | "альянса" | "святилище" | "строителя"
            )
        {
            let y = w.y + w.h / 2;
            if seen.iter().all(|v| v.abs_diff(y) > f.height / 12) {
                seen.push(y);
            }
        }
    }
    if seen.len() < 2 {
        return None;
    }
    let toast = (0, 190, 999, 720);
    let receipt = ["выжившие", "оперативно", "отправлены"];
    let receipt_words: Vec<_> = receipt
        .iter()
        .filter_map(|s| {
            f.words
                .iter()
                .find(|w| at(f, w, 78., toast) && tokens(&w.text) == *s)
        })
        .collect();
    if receipt_words.len() == 3
        && receipt_words.windows(2).all(|p| {
            p[0].x + p[0].w <= p[1].x
                && (p[0].y + p[0].h / 2).abs_diff(p[1].y + p[1].h / 2) < f.height / 40
        })
    {
        return Some(Finding {
            measurement:None,
            scene: DISPATCH_RECEIPT,
            detail: "Игра показала сообщение об отправке. Повторять действие не нужно.",
            target: None,
        });
    }
    let unstable = has(f, "оперативно", 35., toast)
        || has(f, "доктор", 35., toast)
        || has(f, "отправлены", 35., toast);
    let target = if unstable || blocked(f) || occluded(f) {
        None
    } else {
        button(f)
    };
    let detail = if target.is_some() {
        "Доступна быстрая отправка: игра сама перераспределяет выживших по зданиям. Это меняет текущие назначения."
    } else {
        "Видны назначения выживших, но свободная кнопка не подтверждена. Нажатия нет."
    };
    Some(Finding {
        measurement:None,
        scene: "Резиденция: назначения выживших",
        detail,
        target,
    })
}

// The photographed Residence body is a light list and textured portraits. A
// large low-texture dark rectangle over that body is inconsistent with either
// the list or collection, even when OCR picked the wrong language for a dialog.
fn occluded(f: &Frame<'_>) -> bool {
    if f.width < 160 || f.height < 270 {
        return true;
    }
    for iy in 0..15u64 {
        for ix in 0..10u64 {
            let at = |u: u64, v: u64| {
                f.pixel(
                    ((u64::from(f.width) * (35 + ix * 54 + u * 30)) / 1000) as u32,
                    ((u64::from(f.height) * (147 + iy * 43 + v * 18)) / 1000) as u32,
                )
            };
            let mut buckets = [[0u8; 4]; 45];
            let mut n = 0;
            for dy in 0..5 {
                for dx in 0..9 {
                    let Some([r, g, b]) = at(dx, dy) else {
                        return true;
                    };
                    if r.max(g).max(b) <= 102 {
                        buckets[n] = [r, g, b, 1];
                        n += 1;
                    }
                }
            }
            if n < 38 {
                continue;
            }
            for seed in &buckets[..n] {
                if buckets[..n]
                    .iter()
                    .filter(|v| {
                        v[0].abs_diff(seed[0]) <= 9
                            && v[1].abs_diff(seed[1]) <= 9
                            && v[2].abs_diff(seed[2]) <= 9
                    })
                    .count()
                    >= 38
                {
                    return true;
                }
            }
        }
    }
    false
}

fn collection(f: &Frame<'_>) -> Option<Finding> {
    if f.height <= f.width
        || u64::from(f.width) * 100 < u64::from(f.height) * 40
        || u64::from(f.width) * 100 > u64::from(f.height) * 68
    {
        return None;
    }
    if !has(f, "список", 72., (40, 0, 480, 63))
        || !has(f, "выживших", 78., (240, 0, 825, 65))
        || !has(f, "обзор", 68., (10, 52, 350, 137))
        || !has(f, "другое", 75., (695, 110, 990, 210))
        || !has(f, "фильтр", 78., (5, 875, 390, 998))
    {
        return None;
    }
    let mut tab = f
        .words
        .iter()
        .filter(|w| at(f, w, 80., (685, 55, 985, 137)) && tokens(&w.text) == "отправить");
    let t = tab.next()?;
    if tab.next().is_some() {
        return None;
    }
    let x = t.x + t.w / 2;
    let y = t.y + t.h / 2;
    let (a, b) = (
        t.x.checked_sub(f.width / 80)?,
        t.x.checked_add(t.w)?.checked_add(f.width / 80)?,
    );
    let dark = |v: Option<[u8; 3]>| {
        v.is_some_and(|[r, g, b]| {
            (35..110).contains(&r)
                && (42..125).contains(&g)
                && (55..145).contains(&b)
                && g >= r
                && b >= g
                && b - r >= 9
        })
    };
    // Detached background bands on the *inactive* tab. A selected white tab
    // must not be re-opened. The collection filter and other independent labels
    // disambiguate workers from a shop, mail or march dispatch target.
    let target = if !blocked(f) && !occluded(f) && dark(f.pixel(a, y)) && dark(f.pixel(b, y)) {
        Some(Target {
            x,
            y,
            label: "Открыть назначения выживших",
        })
    } else {
        None
    };
    Some(Finding {measurement:None,scene:"Резиденция: коллекция выживших",detail:"Открыта коллекция. Вкладка «Отправить» ведёт к действующим назначениям; переключение вкладки само не меняет работников.",target})
}

fn training(f: &Frame<'_>) -> Option<Finding> {
    // This official guide shows only the modal; never project its crop into a full-screen tap.
    let upper = (0, 0, 999, 650);
    let all = (0, 0, 999, 999);
    if has(f, "training", 72., upper)
        && has(f, "grounds", 72., upper)
        && has(f, "morale", 65., all)
        && has(f, "soldier", 65., all)
        && has(f, "troop", 65., all)
        && has(f, "load", 65., all)
        && (has(f, "train", 70., all)
            || (has(f, "might", 74., all)
                && has(f, "atk", 74., all)
                && has(f, "def", 74., all)
                && has(f, "hp", 74., all)))
    {
        Some(Finding {measurement:None,scene:"Полигон: тренировка",detail:"Выбрана партия солдат. Тренировка расходует зерно и древесину; запуск не выполняется.",target:None})
    } else {
        None
    }
}

pub fn inspect(f: &Frame<'_>) -> Option<Finding> {
    if f.width == 0 || f.height == 0 || f.words.len() > 4096 {
        return None;
    }
    dispatch(f)
        .or_else(|| collection(f))
        .or_else(|| training(f))
}

/// A second bounded look at text in an already identified Residence layout.
/// The regions locate *text*, not touches. Return observations only; never inject
/// catalogue words, remove unrelated OCR (especially price warnings), or act.
pub(crate) fn supplement(
    f: &Frame<'_>,
    provider: &lap_screen_text::TesseractProvider,
) -> Vec<Word> {
    let dispatch_context = f.height > f.width
        && assignment_rows(f)
        && has(f, "святилище", 60., (0, 100, 540, 900))
        && (has(f, "обзор", 55., (5, 32, 370, 155))
            || has(f, "отправить", 55., (600, 32, 985, 155)));
    let list_context = f.height > f.width
        && !assignment_rows(f)
        && has(f, "выживших", 70., (230, 0, 850, 75))
        && (has(f, "другое", 60., (680, 100, 995, 215))
            || has(f, "фильтр", 70., (0, 870, 410, 999)));
    if (!dispatch_context && !list_context) || occluded(f) {
        return vec![];
    }
    // Crop and scale using the current frame dimensions; RGB is deliberate:
    // grayscale can erase the dark outlines around white-on-blue button text.
    let scan = |zone: (u32, u32, u32, u32), wanted: &[&str]| -> Option<Vec<Word>> {
        let (x, y) = (f.width * zone.0 / 1000, f.height * zone.1 / 1000);
        let (cw, ch) = (f.width * zone.2 / 1000 - x, f.height * zone.3 / 1000 - y);
        if cw == 0 || ch == 0 || u64::from(cw) * u64::from(ch) > 600_000 {
            return None;
        }
        let ow = (cw.saturating_mul(3)).clamp(1, 1400);
        let oh = (u64::from(ch) * u64::from(ow) / u64::from(cw)).max(1) as u32;
        if u64::from(ow) * u64::from(oh) > lap_screen_text::MAX_CROP_PIXELS {
            return None;
        }
        let mut roi = image::RgbaImage::new(cw, ch);
        for (u, v, p) in roi.enumerate_pixels_mut() {
            let [r, g, b] = f.pixel(x + u, y + v)?;
            *p = image::Rgba([r, g, b, 255]);
        }
        let enlarged =
            image::imageops::resize(&roi, ow, oh, image::imageops::FilterType::CatmullRom);
        let src = lap_screen_text::Frame::new(
            1,
            ow,
            oh,
            lap_screen_text::PixelFormat::Rgba8,
            enlarged.as_raw(),
        )
        .ok()?;
        let r = lap_screen_text::recognize(
            &src,
            lap_screen_text::Rect {
                x: 0,
                y: 0,
                width: ow,
                height: oh,
            },
            Some(provider),
            lap_screen_text::Approval::ReadOneCrop,
        )
        .ok()?;
        Some(
            r.lines
                .into_iter()
                .flat_map(|l| l.words)
                .filter_map(|s| {
                    if !wanted.contains(&tokens(&s.text).as_str()) || s.confidence < 66. {
                        return None;
                    }
                    let a = s.bounds;
                    let (left, top) = (a.x * cw / ow, a.y * ch / oh);
                    let right = ((a.x + a.width) * cw).div_ceil(ow);
                    let bottom = ((a.y + a.height) * ch).div_ceil(oh);
                    Some(Word {
                        text: s.text,
                        x: x + left,
                        y: y + top,
                        w: right - left,
                        h: bottom - top,
                        confidence: s.confidence,
                    })
                })
                .collect(),
        )
    };
    let mut result = vec![];
    if dispatch_context {
        if let Some(v) = scan(
            (0, 319, 995, 407),
            &["доктор", "выжившие", "оперативно", "отправлены"],
        ) {
            result.extend(v);
        }
        if let Some(v) = scan((250, 912, 747, 995), &["быстрая", "отправка"]) {
            result.extend(v);
        }
    } else {
        if let Some(v) = scan(
            (0, 1, 995, 197),
            &["список", "выживших", "обзор", "все", "отправить", "другое"],
        ) {
            result.extend(v);
        }
        if let Some(v) = scan((0, 911, 350, 995), &["фильтр"]) {
            result.extend(v);
        }
    }
    result
}
/// Only a higher-confidence reading *of the same word at the same place* replaces
/// it; different positions stay ambiguous and unrelated text remains untouched.
pub(crate) fn merge_supplement(words: &mut Vec<Word>, extras: Vec<Word>) {
    for w in extras {
        let canon = tokens(&w.text);
        let close = |v: &Word| {
            let (x, y) = (v.x + v.w / 2, v.y + v.h / 2);
            tokens(&v.text) == canon
                && x.abs_diff(w.x + w.w / 2) <= v.w.max(w.w) / 3
                && y.abs_diff(w.y + w.h / 2) <= v.h.max(w.h) / 2 + 1
        };
        if let Some(v) = words.iter_mut().find(|v| close(v)) {
            if w.confidence > v.confidence {
                *v = w;
            }
        } else if words.len() < 1024 {
            words.push(w);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn w(s: &str, x: u32, y: u32, w: u32, h: u32) -> Word {
        Word {
            text: s.into(),
            x,
            y,
            w,
            h,
            confidence: 95.0,
        }
    }
    fn words() -> Vec<Word> {
        vec![
            w("Обзор", 32, 50, 43, 15),
            w("Отправить", 219, 50, 76, 15),
            w("Святилище", 10, 101, 80, 16),
            w("отправлено:", 190, 101, 56, 14),
            w("0/2", 277, 101, 26, 13),
            w("Хижина", 10, 260, 32, 15),
            w("строителя", 48, 260, 66, 15),
            w("отправлено:", 190, 260, 56, 14),
            w("4/4", 277, 260, 26, 13),
            w("Быстрая", 125, 534, 70, 10),
            w("отправка", 124, 546, 72, 10),
        ]
    }
    fn pixels() -> Vec<u8> {
        let mut p = [205, 205, 205, 255].repeat(320 * 576);
        for y in 530..562 {
            for x in 106..216 {
                let i = (y * 320 + x) * 4;
                p[i..i + 4].copy_from_slice(&[80, 150, 224, 255]);
            }
        }
        p
    }
    fn frame<'a>(p: &'a [u8], ws: &'a [Word]) -> Frame<'a> {
        Frame {
            width: 320,
            height: 576,
            rgba: p,
            words: ws,
        }
    }
    #[test]
    fn dispatch_is_bound_to_labels_counts_and_color() {
        let w = words();
        let p = pixels();
        let t = inspect(&frame(&p, &w)).unwrap().target.unwrap();
        assert_eq!((t.x, t.y, t.label), (160, 545, DISPATCH_LABEL));
        assert!(inspect(&frame(&vec![0; p.len()], &w))
            .unwrap()
            .target
            .is_none());
        let mut missing = words();
        missing.retain(|v| v.text != "4/4");
        assert!(inspect(&frame(&p, &missing)).is_none());
    }
    #[test]
    fn partial_receipt_shop_duplicate_and_bad_boxes_never_target() {
        let p = pixels();
        for other in [
            w("оперативно", 90, 200, 70, 16),
            w("Купить", 60, 300, 40, 16),
            w("Быстрая", 126, 534, 68, 10),
        ] {
            let mut ws = words();
            ws.push(other);
            assert!(inspect(&frame(&p, &ws)).unwrap().target.is_none());
        }
        let mut ws = words();
        ws.last_mut().unwrap().x = u32::MAX;
        assert!(inspect(&frame(&p, &ws)).unwrap().target.is_none());
    }
    #[test]
    fn toast_preempts_unchanged_button() {
        let mut ws = words();
        ws.extend([
            w("выжившие", 5, 210, 61, 14),
            w("оперативно", 78, 210, 74, 14),
            w("отправлены.", 162, 211, 91, 14),
        ]);
        let p = pixels();
        let r = inspect(&frame(&p, &ws)).unwrap();
        assert_eq!(r.scene, DISPATCH_RECEIPT);
        assert!(r.target.is_none());
    }
    #[test]
    fn only_a_known_unselected_dispatch_tab_is_navigable() {
        let mut ws = vec![
            w("Список", 36, 8, 66, 14),
            w("выживших", 116, 8, 100, 14),
            w("Обзор", 30, 43, 40, 13),
            w("Отправить", 222, 43, 73, 13),
            w("Другое", 258, 85, 54, 13),
            w("Фильтр", 22, 548, 50, 14),
        ];
        let mut p = pixels();
        for y in 40..66 {
            for x in 214..305 {
                let i = (y * 320 + x) * 4;
                p[i..i + 4].copy_from_slice(&[62, 77, 91, 255]);
            }
        }
        let r = inspect(&frame(&p, &ws)).unwrap();
        assert_eq!(r.target.unwrap().label, "Открыть назначения выживших");
        ws.push(w("Купить", 60, 300, 49, 12));
        assert!(inspect(&frame(&p, &ws)).unwrap().target.is_none());
        ws.pop();
        assert!(inspect(&frame(&pixels(), &ws)).unwrap().target.is_none());
        ws.pop();
        assert!(inspect(&frame(&p, &ws)).is_none());
    }

    #[test]
    fn foreign_dark_dialog_blocks_even_if_ocr_misses_its_label() {
        let w = words();
        let mut p = pixels();
        for y in 142..247 {
            for x in 72..254 {
                let i = (y * 320 + x) * 4;
                p[i..i + 4].copy_from_slice(&[33, 37, 54, 255]);
            }
        }
        assert!(inspect(&frame(&p, &w)).unwrap().target.is_none());
    }

    #[test]
    fn supplemental_ocr_never_clears_an_overlay_or_a_second_target() {
        let mut ws = vec![
            w("Купить", 60, 300, 49, 12),
            w("отправка", 102, 544, 55, 14),
        ];
        ws[1].confidence = 70.;
        merge_supplement(
            &mut ws,
            vec![
                w("отправка.", 103, 544, 54, 14),
                w("отправка", 162, 544, 54, 14),
            ],
        );
        assert_eq!(ws.len(), 3);
        assert!(ws.iter().any(|a| a.text == "Купить"));
        assert!(ws
            .iter()
            .filter(|a| tokens(&a.text) == "отправка")
            .all(|a| a.confidence > 90.));
    }
    #[test]
    fn training_is_read_only() {
        let ws = [
            "Training", "Grounds", "Morale", "Soldier", "Troop", "Load", "Train",
        ]
        .iter()
        .enumerate()
        .map(|(i, s)| w(s, 8, 10 + i as u32 * 22, 60, 14))
        .collect::<Vec<_>>();
        let p = pixels();
        let r = inspect(&frame(&p, &ws)).unwrap();
        assert!(r.target.is_none());
        assert_eq!(r.scene, "Полигон: тренировка");
        assert!(inspect(&frame(&p, &ws[1..])).is_none());
    }
}
