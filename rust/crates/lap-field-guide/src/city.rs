//! Last Asylum city observations. Coordinates are measured on the supplied frame;
//! all boxes below are search windows, never tap fallbacks. See docs/gameplay/city.md.
use crate::{Finding, Frame, Target, Word};

type Region = [u32; 4]; // inclusive [left, top, right, bottom] in thousandths
const ANY: Region = [0, 0, 1000, 1000];

fn center(w: &Word) -> (u32, u32) {
    (w.x + w.w / 2, w.y + w.h / 2)
}

fn words<'a>(f: &'a Frame<'_>, key: &str, a: Region, min: f32) -> Vec<&'a Word> {
    f.words
        .iter()
        .filter(|w| {
            if !(min..=100.0).contains(&w.confidence)
                || w.w == 0
                || w.h == 0
                || w.x.checked_add(w.w).is_none_or(|x| x > f.width)
                || w.y.checked_add(w.h).is_none_or(|y| y > f.height)
                || w.text.len() > 96
            {
                return false;
            }
            let (x, y) = center(w);
            let x = x * 1000 / f.width;
            let y = y * 1000 / f.height;
            (a[0]..=a[2]).contains(&x)
                && (a[1]..=a[3]).contains(&y)
                && w.text.trim().to_lowercase() == key
        })
        .collect()
}

fn has(f: &Frame<'_>, key: &str, area: Region) -> bool {
    !words(f, key, area, 72.0).is_empty()
}

fn row(a: &Word, b: &Word) -> bool {
    center(a).1.abs_diff(center(b).1) <= a.h.min(b.h) / 2 + 1
}

fn stats(f: &Frame<'_>) -> bool {
    has(f, "might", [0, 180, 400, 390])
        && has(f, "hero", [0, 270, 400, 550])
        && has(f, "cap", [0, 270, 480, 470])
        && has(f, "atk", [0, 325, 450, 535])
        && has(f, "def", [0, 360, 450, 560])
}

fn green(rgb: [u8; 3]) -> bool {
    let [r, g, b] = rgb.map(i16::from);
    g >= 115 && g - r >= 28 && g - b >= 56
}

fn blocked(f: &Frame<'_>) -> bool {
    f.words.iter().any(|w| {
        if w.confidence < 52.0
            || w.confidence > 100.0
            || w.w == 0
            || w.h == 0
            || w.x.saturating_add(w.w) > f.width
            || w.y.saturating_add(w.h) > f.height
        {
            return false;
        }
        let (x, y) = center(w);
        (100..=900).contains(&(x * 1000 / f.width))
            && (180..=840).contains(&(y * 1000 / f.height))
            && matches!(
                w.text
                    .trim_matches(|c: char| !c.is_alphabetic())
                    .to_lowercase()
                    .as_str(),
                "buy"
                    | "purchase"
                    | "confirm"
                    | "cancel"
                    | "password"
                    | "login"
                    | "advertisement"
                    | "купить"
                    | "покупка"
                    | "подтвердить"
                    | "отмена"
                    | "пароль"
            )
    })
}
fn walls_target(f: &Frame<'_>) -> Option<Target> {
    // One exact, inspectable navigation only. No button-colour-only detection.
    // The known image has a red Walls Lv.3 row and separate green Obtain buttons.
    if blocked(f) {
        return None;
    }
    let all_go = words(f, "go", ANY, 35.0);
    let [go] = all_go.as_slice() else { return None };
    if go.confidence < 88.0 || !has(f, "go", [630, 485, 940, 745]) {
        return None;
    }
    let wa = words(f, "walls", [60, 485, 490, 745], 85.0);
    let le = words(f, "lv.3", [60, 485, 560, 745], 85.0);
    let ([walls], [level]) = (wa.as_slice(), le.as_slice()) else {
        return None;
    };
    let (x, y) = center(go);
    if !row(walls, level)
        || !row(level, go)
        || !row(walls, go)
        || walls.x + walls.w > level.x
        || level.x + level.w >= go.x
        || level.x - (walls.x + walls.w) > f.width / 12
        || !words(f, "obtain", [620, 520, 960, 815], 75.0)
            .iter()
            .any(|o| center(o).1 > y + go.h && center(o).0.abs_diff(x) < f.width / 14)
    {
        return None;
    }

    // Reject a grayscale/disabled navigation button and red text that no longer
    // indicates a missing prerequisite. Sample *around* the OCR glyph, never
    // use source coordinates as the output.
    let dx = go.h.checked_mul(2)?.max(go.w / 2 + 1);
    let colours = [
        (x.checked_sub(dx)?, y),
        (x.checked_add(dx)?, y),
        (x.checked_sub(go.h)?, y.checked_sub(go.h)?),
        (x.checked_add(go.h)?, y.checked_add(go.h)?),
    ];
    if colours
        .iter()
        .filter(|&&(xx, yy)| f.pixel(xx, yy).is_some_and(green))
        .count()
        < 3
    {
        return None;
    }
    let mut red_count = 0;
    for yg in 1..6 {
        for xg in 1..12 {
            let xx = walls.x + walls.w * xg / 12;
            let yy = walls.y + walls.h * yg / 6;
            if f.pixel(xx, yy).is_some_and(|[r, g, b]| {
                r > 135 && i16::from(r) - i16::from(g) > 40 && i16::from(r) - i16::from(b) > 35
            }) {
                red_count += 1;
            }
        }
    }
    (red_count >= 4).then_some(Target {
        x,
        y,
        label: "Перейти к требованию: стены ур. 3",
    })
}

pub fn inspect(f: &Frame<'_>) -> Option<Finding> {
    if !(240..=4096).contains(&f.width)
        || !(360..=8192).contains(&f.height)
        || !(400..=710).contains(&(f.width * 1000 / f.height))
        || f.rgba.len()
            != (f.width as usize)
                .checked_mul(f.height as usize)?
                .checked_mul(4)?
        || f.words.len() > 1500
    {
        return None;
    }
    if stats(f) {
        if has(f, "sanctuary", [255, 65, 815, 290]) && has(f, "antitoxin", [220, 130, 760, 335]) {
            let target = walls_target(f);
            if target.is_some() || has(f, "cost", [300, 455, 700, 635]) {
                let detail = if target.is_some() {
                    "Не хватает уровня стен. Найден переход к стенам, не кнопка улучшения."
                } else {
                    "Открыты параметры и стоимость улучшения. Расход ресурсов не разрешён."
                };
                return Some(Finding {
                    measurement:None,
                    scene: "Улучшение святилища",
                    detail,
                    target,
                });
            }
        }
        if has(f, "reward", [255, 455, 750, 655])
            && has(f, "new", [110, 620, 650, 825])
            && has(f, "buildings", [200, 620, 820, 825])
            && has(f, "watchtower", [80, 805, 540, 980])
            && has(f, "squad", [485, 805, 900, 980])
            && has(f, "2", [535, 805, 960, 980])
        {
            return Some(Finding { measurement:None, scene: "Новые здания святилища",
                detail: "На экране результата указаны сторожевая башня и отряд 2. Получение награды не подтверждено.",
                target: None });
        }
    }

    // Russian city HUD. Isolated chat, world map, a generic menu or a single
    // building label is not a match. This route can never produce a coordinate.
    let lower_right = [700, 540, 1000, 935];
    if has(f, "мир", [730, 875, 1000, 1000])
        && (has(f, "герой", [0, 875, 310, 1000]) || has(f, "герои", [0, 875, 310, 1000]))
        && has(f, "альянс", lower_right)
        && has(f, "почта", lower_right)
        && (has(f, "сумка", lower_right)
            || (has(f, "улучшите", [0, 787, 550, 940]) && has(f, "склад", [0, 787, 650, 940])))
        && ["лесопилка", "ферма", "мастерская", "хижина"]
            .iter()
            .filter(|&&key| has(f, key, [50, 180, 865, 840]))
            .count()
            >= 2
    {
        return Some(Finding {
            measurement:None,
            scene: "Город: производственный квартал",
            detail:
                "Виден игровой город и подписи построек. Наличие готового сбора не установлено.",
            target: None,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    const W: u32 = 500;
    const H: u32 = 900;

    fn word(s: &str, x: u32, y: u32, w: u32, h: u32) -> Word {
        Word {
            text: s.to_string(),
            x,
            y,
            w,
            h,
            confidence: 96.0,
        }
    }
    fn panel() -> Vec<Word> {
        vec![
            word("Sanctuary", 210, 125, 105, 19),
            word("Antitoxin", 220, 200, 75, 15),
            word("Might", 35, 263, 55, 18),
            word("Hero", 35, 300, 35, 17),
            word("Cap", 130, 300, 28, 17),
            word("ATK", 80, 385, 30, 17),
            word("DEF", 80, 424, 30, 17),
            word("Cost", 225, 470, 40, 18),
            word("Walls", 80, 515, 50, 16),
            word("Lv.3", 137, 515, 37, 16),
            word("Go", 415, 520, 20, 11),
            word("Obtain", 400, 567, 54, 14),
        ]
    }
    fn paint(a: &mut [u8], x: u32, y: u32, w: u32, h: u32, c: [u8; 3]) {
        for yy in y..y + h {
            for xx in x..x + w {
                let i = ((yy * W + xx) * 4) as usize;
                a[i..i + 3].copy_from_slice(&c);
            }
        }
    }
    fn pixels() -> Vec<u8> {
        let mut a = vec![255; (W * H * 4) as usize];
        paint(&mut a, 375, 504, 97, 42, [117, 180, 56]);
        paint(&mut a, 80, 515, 50, 16, [216, 55, 65]);
        a
    }
    fn check(ws: &[Word], a: &[u8]) -> Option<Finding> {
        inspect(&Frame {
            width: W,
            height: H,
            words: ws,
            rgba: a,
        })
    }
    #[test]
    fn missing_walls_is_only_a_navigation_candidate() {
        let mut ws = panel();
        let a = pixels();
        let t = check(&ws, &a).unwrap().target.unwrap();
        assert_eq!((t.x, t.y), (425, 525));
        // Button moves within the verified row: no constant-coordinate fallback.
        ws[10].x = 405;
        assert_eq!(check(&ws, &a).unwrap().target.unwrap().x, 415);
    }
    #[test]
    fn unknown_rows_disabled_colors_and_duplicate_go_never_propose_input() {
        let full = panel();
        let a = pixels();
        for change in 0..8 {
            let mut ws = panel();
            match change {
                0 => ws[10].text = "Obtain".into(),
                1 => ws[10].confidence = 51.0,
                2 => ws[10].y += 55,
                3 => ws[9].text = "Lv.4".into(),
                4 => ws.push(word("Go", 77, 81, 18, 11)),
                5 => ws[8].confidence = f32::NAN,
                6 => ws[11].text = "Instant".into(),
                _ => ws.push(word("Purchase?", 120, 320, 75, 17)),
            }
            assert!(
                check(&ws, &a).unwrap().target.is_none(),
                "variation {change}"
            );
        }
        let mut b = a.clone();
        paint(&mut b, 375, 504, 97, 42, [153, 153, 153]);
        assert!(check(&full, &b).unwrap().target.is_none());
        let mut b = a;
        paint(&mut b, 80, 515, 50, 16, [230, 230, 230]);
        assert!(check(&full, &b).unwrap().target.is_none());
    }
    #[test]
    fn reward_panel_is_not_a_command_or_generic_hero_screen() {
        let a = pixels();
        let mut ws: Vec<_> = panel().into_iter().skip(2).take(5).collect();
        for (s, x, y) in [
            ("Reward", 198, 500),
            ("New", 88, 640),
            ("Buildings", 149, 640),
            ("Watchtower", 105, 808),
            ("Squad", 280, 808),
            ("2", 335, 808),
        ] {
            ws.push(word(s, x, y, 34, 13));
        }
        assert_eq!(check(&ws, &a).unwrap().scene, "Новые здания святилища");
        assert!(check(&ws, &a).unwrap().target.is_none());
        ws.pop();
        assert!(check(&ws, &a).is_none());
    }
    #[test]
    fn city_requires_hud_and_distinct_buildings() {
        let a = pixels();
        let mut ws = vec![
            word("Герои", 20, 860, 70, 19),
            word("Мир", 440, 857, 38, 19),
            word("Альянс", 447, 575, 51, 14),
            word("Почта", 448, 660, 43, 14),
            word("Сумка", 447, 735, 44, 14),
            word("Лесопилка", 98, 370, 78, 15),
            word("Ферма", 118, 450, 49, 15),
        ];
        assert!(check(&ws, &a).unwrap().target.is_none());
        ws.pop();
        assert!(check(&ws, &a).is_none());
        ws.push(word("Лесопилка", 168, 540, 80, 15));
        assert!(check(&ws, &a).is_none());
    }
    #[test]
    fn no_receipt_from_title_or_truncated_frame() {
        let ws = panel();
        let a = pixels();
        assert!(check(&ws[..2], &a).is_none());
        assert!(check(&ws, &a[..10]).is_none());
        let mut ws = ws;
        ws[0].x = u32::MAX;
        assert!(check(&ws, &a).is_none());
    }
}

/// Optional, tightly scoped second look at white lettering *within the identified
/// prerequisite row*. Called only inside the locally requested screenshot scan.
/// No game image, glyph template, coordinates or OCR result are persisted.
pub(crate) fn prerequisite_words(
    f: &Frame<'_>,
    p: &lap_screen_text::TesseractProvider,
) -> Option<[Word; 2]> {
    use image::{
        imageops::{replace, resize, FilterType},
        GrayImage, Luma,
    };
    use lap_screen_text as o;
    if !f.valid()
        || !stats(f)
        || !has(f, "sanctuary", [255, 65, 815, 290])
        || !has(f, "antitoxin", [220, 130, 760, 335])
        || blocked(f)
        || !words(f, "go", ANY, 35.0).is_empty()
    {
        return None;
    }
    let wa = words(f, "walls", [60, 485, 490, 745], 85.0);
    let le = words(f, "lv.3", [60, 485, 560, 745], 85.0);
    let ([walls], [level]) = (wa.as_slice(), le.as_slice()) else {
        return None;
    };
    if !row(walls, level)
        || walls.x + walls.w > level.x
        || level.x - (walls.x + walls.w) > f.width / 12
        || !(6..=60).contains(&walls.h)
    {
        return None;
    }
    let x0 = f.width * 65 / 100;
    let x1 = f.width * 97 / 100;
    let cy = center(walls).1;
    let radius = walls.h * 3 / 2 + 2;
    let y0 = cy.checked_sub(radius)?;
    let y1 = cy.checked_add(walls.h * 8)?.checked_add(2)?;
    let (w, h) = (x1.checked_sub(x0)?, y1.checked_sub(y0)?);
    let (scale, pad) = ((650_u32 / w.max(1)).clamp(1, 4), 15u32);
    let (mw, mh) = (w * scale + pad * 2, h * scale + pad * 2);
    if y1 > f.height || mw > 1536 || mh > 768 || mw * mh > 512 * 1024 {
        return None;
    }
    let mut mask = GrayImage::from_pixel(w, h, Luma([255]));
    for yy in 0..h {
        for xx in 0..w {
            let c = f.pixel(x0 + xx, y0 + yy)?;
            let lo = *c.iter().min()?;
            let hi = *c.iter().max()?;
            if lo > 205 && hi - lo < 55 {
                mask.put_pixel(xx, yy, Luma([0]));
            }
        }
    }
    let larger = resize(&mask, w * scale, h * scale, FilterType::Triangle);
    let mut padded = GrayImage::from_pixel(mw, mh, Luma([255]));
    replace(&mut padded, &larger, i64::from(pad), i64::from(pad));
    let rgb = image::DynamicImage::ImageLuma8(padded).to_rgb8();
    let sample = o::Frame::new(1, mw, mh, o::PixelFormat::Rgb8, rgb.as_raw()).ok()?;
    let result = o::recognize(
        &sample,
        o::Rect {
            x: 0,
            y: 0,
            width: mw,
            height: mh,
        },
        Some(p),
        o::Approval::ReadOneCrop,
    )
    .ok()?;
    let mut rec: Vec<_> = result.lines.into_iter().flat_map(|l| l.words).collect();
    if rec.len() < 2 || rec.len() > 8 {
        return None;
    }
    rec.sort_by_key(|i| i.bounds.y + i.bounds.height / 2);
    // Require the first control to say exactly Go and the following control to
    // say exactly Obtain. A paid label, a second Go, or an earlier obstruction
    // makes the narrow read unusable; we do not fuzzy-match either label.
    if !rec[0].text.eq_ignore_ascii_case("go")
        || !rec[1].text.eq_ignore_ascii_case("obtain")
        || rec
            .iter()
            .skip(1)
            .any(|w| w.text.eq_ignore_ascii_case("go"))
        || !(88.0..=100.0).contains(&rec[0].confidence)
        || !(80.0..=100.0).contains(&rec[1].confidence)
    {
        return None;
    }
    let convert = |i: &o::Word, name: &str| {
        let b = i.bounds;
        if b.x < pad || b.y < pad || b.x + b.width > mw - pad || b.y + b.height > mh - pad {
            return None;
        }
        Some(Word {
            text: name.to_owned(),
            x: x0 + (b.x - pad) / scale,
            y: y0 + (b.y - pad) / scale,
            w: b.width.div_ceil(scale),
            h: b.height.div_ceil(scale),
            confidence: i.confidence,
        })
    };
    let pair = [convert(&rec[0], "Go")?, convert(&rec[1], "Obtain")?];
    let mut augmented = f.words.to_vec();
    augmented.extend_from_slice(&pair);
    let check = Frame {
        width: f.width,
        height: f.height,
        rgba: f.rgba,
        words: &augmented,
    };
    walls_target(&check)?;
    Some(pair)
}
