//! City production, read-only. No simulated credit is inferred from a frame.
use crate::{Finding, Frame, Target, Word};

fn norm(w: &Word) -> String {
    w.text
        .trim_matches(|c: char| !c.is_alphanumeric() && c != '+' && c != '/')
        .to_lowercase()
}
fn word(w: &Word, name: &str) -> bool {
    w.confidence >= 55.0 && norm(w) == name
}
fn cx(w: &Word) -> u32 {
    w.x + w.w / 2
}
fn cy(w: &Word) -> u32 {
    w.y + w.h / 2
}
fn blocked(f: &Frame<'_>) -> bool {
    f.words.iter().any(|w| {
        w.confidence >= 50.
            && matches!(
                norm(w).as_str(),
                "купить"
                    | "купите"
                    | "покупка"
                    | "ускорить"
                    | "оплатить"
                    | "подтвердить"
                    | "checkout"
                    | "purchase"
                    | "buy"
                    | "confirm"
                    | "upgrade"
                    | "улучшить"
            )
    })
}
fn flask(f: &Frame<'_>, x: i32, y: i32, r: i32) -> bool {
    let point = |i: i32, j: i32| {
        f.pixel((x + i * r / 16) as u32, (y + j * r / 16) as u32)
            .unwrap_or_default()
    };
    let blue = |[a, g, b]: [u8; 3]| {
        b > 106 && b > a.saturating_add(32) && g > a.saturating_add(17) && b > g.saturating_add(7)
    };
    let green =
        |[a, g, b]: [u8; 3]| g > 151 && g > a.saturating_add(29) && g > b.saturating_add(30);
    let pale = |[a, g, b]: [u8; 3]| {
        a > 157 && g > 158 && b > 150 && a.abs_diff(g) < 32 && b.abs_diff(g) < 31
    };
    if !blue(point(0, 0)) || !green(point(8, -2)) {
        return false;
    }
    let votes = |s: &[(i32, i32)], p: fn([u8; 3]) -> bool| {
        s.iter().filter(|&&(i, j)| p(point(i, j))).count()
    };
    votes(&[(0, -2), (-2, -1), (0, 1), (-1, 0), (1, -1)], blue) >= 3
        && votes(&[(8, -4), (9, -1), (8, 1), (7, 2)], green) >= 3
        && votes(&[(-9, -7), (-8, -9), (-10, -5), (-7, -8)], pale) >= 3
        && votes(&[(-12, 9), (-10, 9), (10, 9), (11, 9), (7, 10)], pale) >= 2
}
fn has_hud(f: &Frame<'_>) -> bool {
    let at = |s: &str, bottom: u32| {
        f.words
            .iter()
            .any(|w| word(w, s) && cx(w) > f.width * 3 / 4 && cy(w) > f.height * bottom / 100)
    };
    at("мир", 88) && (at("почта", 65) || at("сумка", 75))
}
/// Return a flask only when the town HUD AND the two-line workshop name AND a
/// locally matched badge agree. Labels on the map or flask-shaped HUD buttons
/// do not satisfy these independent signals. No centre is saved or clicked.
pub fn inspect_antitoxin(f: &Frame<'_>) -> Option<Finding> {
    if !f.valid()
        || f.width < 240
        || f.height < f.width * 4 / 3
        || f.height > f.width * 3
        || !has_hud(f)
        || blocked(f)
        || crate::resources::blocking_modal(f)
    {
        return None;
    }
    // OCR-heavy clutter or dozens of names isn't a known city block.
    let labels: Vec<_> = f
        .words
        .iter()
        .filter(|w| word(w, "мастерская"))
        .take(9)
        .collect();
    if labels.len() > 8 {
        return None;
    }
    for a in labels {
        if a.y < f.height / 7
            || a.y > f.height * 80 / 100
            || cx(a) < f.width / 10
            || cx(a) > f.width * 86 / 100
        {
            continue;
        }
        let paired = f
            .words
            .iter()
            .filter(|w| {
                word(w, "противоядий")
                    && cx(w).abs_diff(cx(a)) <= a.w / 3
                    && cy(w) > cy(a)
                    && cy(w) - cy(a) <= a.h.saturating_mul(3)
            })
            .count()
            == 1;
        if !paired {
            continue;
        }
        // The size of the *observed label*, and screen size, bound the small
        // area above it. The silhouette determines the final marker, not OCR.
        let w = f.width as i32;
        let x = cx(a) as i32;
        let y = a.y as i32;
        let mut candidates: Vec<(i32, i32, i32)> = Vec::new();
        let stride = (w / 750).max(1) as usize;
        for yy in (y - w / 9..=y - w / 24).step_by(stride) {
            for xx in (x - w / 55..=x + w / 55).step_by(stride) {
                for rr in [11, 14, 17, 20, 23].map(|n| (n * w + 296) / 592) {
                    if flask(f, xx, yy, rr) {
                        if !candidates
                            .iter()
                            .any(|(px, py, pr)| (px - xx).abs() <= *pr && (py - yy).abs() <= *pr)
                        {
                            candidates.push((xx, yy, rr));
                            if candidates.len() > 1 {
                                break;
                            }
                        }
                    }
                }
                if candidates.len() > 1 {
                    break;
                }
            }
            if candidates.len() > 1 {
                break;
            }
        }
        if let [(x, y, _)] = candidates.as_slice() {
            return Some(Finding {measurement:None,scene:"Город · противоядие",detail:"Над подписанной мастерской видна колба с продукцией. Это подсказка, а не подтверждение получения.",target:Some(Target{x:*x as u32,y:*y as u32,label:"Метка противоядия"})});
        }
    }
    None
}

fn one<'a>(f: &Frame<'a>, text: &str) -> Option<&'a Word> {
    let mut it = f.words.iter().filter(|w| word(w, text));
    let w = it.next()?;
    it.next().is_none().then_some(w)
}
fn beside(a: &Word, b: &Word) -> bool {
    a.x + a.w <= b.x
        && b.x - (a.x + a.w) <= a.h.max(b.h) * 2
        && cy(a).abs_diff(cy(b)) < a.h.max(b.h)
}
fn rate(s: &str) -> Option<u64> {
    let s = s.strip_prefix('+')?;
    let mut groups = s.split(',');
    let n = groups.next()?;
    if n.is_empty()
        || (n.len() > 3 && s.contains(','))
        || !n.bytes().all(|b| b.is_ascii_digit())
        || groups.any(|p| p.len() != 3 || !p.bytes().all(|b| b.is_ascii_digit()))
        || s.len() > 15
    {
        return None;
    }
    let n = s.replace(',', "").parse().ok()?;
    (n > 0).then_some(n)
}
/// Reads the displayed EN hourly output from an open Herb Garden details
/// card. This is a rate, not accrued stock, a collection action or a receipt.
pub fn herb_output_per_hour(f: &Frame<'_>) -> Option<u64> {
    if !f.valid() || blocked(f) {
        return None;
    }
    let herb = one(f, "herb")?;
    let garden = one(f, "garden")?;
    let building = one(f, "building")?;
    let details = one(f, "details")?;
    let out = one(f, "output/hour")?;
    if !beside(herb, garden)
        || !beside(building, details)
        || cy(building) <= cy(herb)
        || cy(out) <= cy(building)
        || cy(out) - cy(herb) > herb.h * 17
        || cx(out) >= cx(garden)
    {
        return None;
    }
    let level = f.words.iter().any(|w| {
        w.confidence >= 50.
            && norm(w)
                .strip_prefix("lv.")
                .is_some_and(|s| s.parse::<u8>().is_ok_and(|v| v > 0))
            && cx(w).abs_diff(cx(herb)) < herb.w
            && cy(w) > cy(herb)
            && cy(w) < cy(building)
    });
    let production_cap = one(f, "max")
        .zip(one(f, "production"))
        .zip(one(f, "time"))
        .is_some_and(|((m, p), t)| {
            beside(m, p)
                && beside(p, t)
                && cy(m) > cy(out)
                && cy(m) - cy(out) < out.h.max(1) * 13
                && cx(m).abs_diff(cx(out)) < out.w
        });
    if !(level || production_cap) {
        return None;
    }
    let mut values = f.words.iter().filter_map(|w| {
        if w.confidence < 65.
            || cy(w).abs_diff(cy(out)) > out.h
            || w.x <= out.x + out.w
            || w.x - out.x > out.h * 32
        {
            return None;
        }
        let v = rate(w.text.trim())?;
        // Green foreground is a production statistic on the light details card.
        let mut green = 0;
        let mut light = 0;
        for y in (w.y..w.y + w.h).step_by((w.h / 12).max(1) as usize) {
            for x in (w.x..w.x + w.w).step_by((w.w / 45).max(1) as usize) {
                let [r, g, b] = f.pixel(x, y)?;
                green += u32::from(g > 60 && g > r.saturating_add(35) && g > b.saturating_add(30));
                light += u32::from(r > 155 && g > 155 && b > 165);
            }
        }
        (green >= 3 && light >= 4).then_some(v)
    });
    let r = values.next()?;
    values.next().is_none().then_some(r)
}
pub fn inspect_herb(f: &Frame<'_>) -> Option<Finding> {
    herb_output_per_hour(f).map(|rate|Finding {measurement:Some(crate::Measurement::HerbHourly(rate)),scene:"Цветник · производство травы",detail:"В открытой карточке цветника указана выработка травы в час. Это не накопленный запас: метка для сбора не подтверждена.",target:None})
}

#[cfg(test)]
mod tests {
    use super::*;
    const W: u32 = 592;
    const H: u32 = 936;
    fn w(s: &str, x: u32, y: u32, b: u32, h: u32) -> Word {
        Word {
            text: s.into(),
            x,
            y,
            w: b,
            h,
            confidence: 92.,
        }
    }
    fn rect(img: &mut [u8], x: u32, y: u32, width: u32, height: u32, c: [u8; 3]) {
        for j in y..y + height {
            for i in x..x + width {
                let idx = ((j * W + i) * 4) as usize;
                img[idx..idx + 3].copy_from_slice(&c);
                img[idx + 3] = 255;
            }
        }
    }
    fn scene<'a>(pixels: &'a [u8], words: &'a [Word]) -> Frame<'a> {
        Frame {
            width: W,
            height: H,
            rgba: pixels,
            words,
        }
    }
    fn card() -> (Vec<u8>, Vec<Word>) {
        let mut v = vec![235; (W * H * 4) as usize];
        v.chunks_exact_mut(4).for_each(|p| p[3] = 255);
        rect(&mut v, 425, 236, 30, 7, [0, 133, 33]);
        (
            v,
            vec![
                w("Herb", 225, 32, 65, 21),
                w("Garden", 298, 32, 100, 21),
                w("Lv.13", 225, 85, 58, 14),
                w("Building", 216, 168, 91, 16),
                w("Details", 315, 168, 71, 16),
                w("Output/Hour", 60, 232, 140, 20),
                w("+8,152", 416, 232, 88, 22),
            ],
        )
    }
    fn flasks() -> (Vec<u8>, Vec<Word>) {
        let mut im = vec![0; (W * H * 4) as usize];
        im.chunks_exact_mut(4)
            .for_each(|p| p.copy_from_slice(&[62, 68, 77, 255]));
        // Abstract colour swatches, not cropped/sampled game assets.
        let (x, y) = (300, 410);
        rect(&mut im, x - 14, y - 11, 28, 23, [202, 202, 202]);
        rect(&mut im, x - 3, y - 5, 6, 9, [63, 107, 148]);
        rect(&mut im, x + 5, y - 6, 9, 13, [99, 188, 104]);
        (
            im,
            vec![
                w("Мир", 505, 900, 60, 21),
                w("Почта", 510, 780, 48, 18),
                w("Мастерская", 268, 450, 64, 10),
                w("противоядий", 258, 464, 85, 11),
            ],
        )
    }
    #[test]
    fn positive_antitoxin_binds_visible_label_and_badge() {
        let (p, ws) = flasks();
        let t = inspect_antitoxin(&scene(&p, &ws)).unwrap().target.unwrap();
        assert!(t.x.abs_diff(300) < 6 && t.y.abs_diff(410) < 6);
        assert!(inspect_herb(&scene(&p, &ws)).is_none());
    }
    #[test]
    fn antitoxin_fails_closed_without_context() {
        let (p, ws) = flasks();
        for index in 0..4 {
            let mut b = ws.clone();
            b.remove(index);
            assert!(inspect_antitoxin(&scene(&p, &b)).is_none());
        }
        let mut b = ws.clone();
        b[3].x -= 125;
        assert!(inspect_antitoxin(&scene(&p, &b)).is_none());
        let mut b = ws.clone();
        b[3].text = "лесопилка".into();
        assert!(inspect_antitoxin(&scene(&p, &b)).is_none());
    }
    #[test]
    fn antitoxin_rejects_wrong_colour_and_overlay() {
        let (mut p, mut ws) = flasks();
        ws.push(w("Buy", 240, 320, 86, 24));
        assert!(inspect_antitoxin(&scene(&p, &ws)).is_none());
        ws.pop();
        rect(&mut p, 296, 404, 9, 10, [146, 88, 30]);
        assert!(inspect_antitoxin(&scene(&p, &ws)).is_none());
        let (mut p, ws) = flasks();
        rect(&mut p, 93, 280, 407, 195, [64, 34, 41]);
        assert!(inspect_antitoxin(&scene(&p, &ws)).is_none());
    }
    #[test]
    fn herb_reads_rate_not_stock_or_target() {
        let (p, ws) = card();
        let f = scene(&p, &ws);
        assert_eq!(herb_output_per_hour(&f), Some(8152));
        assert!(inspect_herb(&f).unwrap().target.is_none());
        assert!(inspect_antitoxin(&f).is_none());
        assert_eq!(rate("+1,000,000"), Some(1_000_000));
        for num in ["8152", "+0", "+8,15", "+-3", "+9.1K", "+8,152h"] {
            assert_eq!(rate(num), None);
        }
    }
    #[test]
    fn herb_rejects_storage_shop_conflict_and_unreadable_values() {
        let (mut p, ws) = card();
        let mut b = ws.clone();
        b[1].text = "Storage".into();
        assert!(inspect_herb(&scene(&p, &b)).is_none());
        let mut b = ws.clone();
        b[6].confidence = 41.;
        assert!(inspect_herb(&scene(&p, &b)).is_none());
        let mut b = ws.clone();
        b.push(w("Buy", 40, 420, 65, 23));
        assert!(inspect_herb(&scene(&p, &b)).is_none());
        let mut b = ws.clone();
        b.push(b[6].clone());
        assert!(inspect_herb(&scene(&p, &b)).is_none());
        rect(&mut p, 415, 230, 92, 28, [220, 222, 229]);
        assert!(inspect_herb(&scene(&p, &ws)).is_none());
    }
    #[test]
    fn invalid_geometry_is_never_an_observation() {
        let f = Frame {
            width: u32::MAX,
            height: u32::MAX,
            rgba: &[],
            words: &[],
        };
        assert_eq!(inspect_herb(&f), None);
        assert_eq!(inspect_antitoxin(&f), None);
    }
}
