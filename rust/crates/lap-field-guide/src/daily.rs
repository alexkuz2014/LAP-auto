//! English Daily Quests → Daily. Single-frame observation, no device input.
//! See docs/gameplay/daily.md. The button shape is not a universal "green means go" rule.
use crate::{Finding, Frame, Target, Word};

const SCENE: &str = "Ежедневные задания";
const READY: &str = "Найдена завершённая строка и её зелёная кнопка Claim.";
const VIEW: &str = "Открыта вкладка Daily. Подтверждённой кнопки получения нет.";

fn px(f: &Frame<'_>, per_mille: u32) -> u32 {
    (f.width * per_mille + 500) / 1000
}

fn center(w: &Word) -> (u32, u32) {
    (w.x + w.w / 2, w.y + w.h / 2)
}

fn valid(f: &Frame<'_>, w: &Word) -> bool {
    w.confidence.is_finite()
        && w.confidence >= 75.0
        && w.confidence <= 100.0
        && w.w > 0
        && w.h > 0
        && w.text.len() <= 128
        && w.x.checked_add(w.w).is_some_and(|x| x <= f.width)
        && w.y.checked_add(w.h).is_some_and(|y| y <= f.height)
}

fn unique<'a>(f: &'a Frame<'_>, text: &str, x: (u32, u32), y: (u32, u32)) -> Option<&'a Word> {
    let mut m = f.words.iter().filter(|w| {
        if !valid(f, w) || !w.text.eq_ignore_ascii_case(text) {
            return false;
        }
        let (cx, cy) = center(w);
        (px(f, x.0)..=px(f, x.1)).contains(&cx) && (px(f, y.0)..=px(f, y.1)).contains(&cy)
    });
    let word = m.next()?;
    m.next().is_none().then_some(word)
}

fn header(f: &Frame<'_>) -> bool {
    let Some(t) = unique(f, "Daily", (100, 350), (15, 115)) else {
        return false;
    };
    let Some(q) = unique(f, "Quests", (260, 550), (15, 115)) else {
        return false;
    };
    let Some(l) = unique(f, "Main", (120, 360), (115, 245)) else {
        return false;
    };
    let Some(r) = unique(f, "Daily", (600, 860), (115, 245)) else {
        return false;
    };
    let (_, y) = center(t);
    let (_, qy) = center(q);
    let (_, ly) = center(l);
    let (_, ry) = center(r);
    if t.x + t.w > q.x
        || q.x - (t.x + t.w) > px(f, 45)
        || y.abs_diff(qy) > px(f, 15)
        || ry.abs_diff(ly) > px(f, 18)
        || ly < y + px(f, 55)
    {
        return false;
    }
    // Main is the dark inactive tab and Daily the light selected one. Two text-free
    // samples per tab prevent reversing the labels on the Main tab.
    [60,415].iter().all(|&x| matches!(f.pixel(px(f,x),ly),Some([r,g,b])
        if (42..=102).contains(&r) && (55..=122).contains(&g) && (70..=145).contains(&b) && r<g && g<b))
        && [570,886].iter().all(|&x| matches!(f.pixel(px(f,x),ry),Some([r,g,b])
        if (168..=219).contains(&r) && r<=g && g<=b && b.saturating_sub(r)<35))
}

fn complete_ratio(s: &str) -> Option<u32> {
    let (a, b) = s.strip_prefix('(')?.strip_suffix(')')?.split_once('/')?;
    if a != b || a.len() > 8 || a.is_empty() || a.starts_with('0') {
        return None;
    }
    let digits: String = a.chars().filter(|&c| c != ',').collect();
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if a.contains(',') {
        let mut parts = a.split(',');
        if !(1..=3).contains(&parts.next()?.len()) || parts.any(|p| p.len() != 3) {
            return None;
        }
    }
    digits.parse::<u32>().ok().filter(|n| *n > 0)
}

fn known_completed_row(f: &Frame<'_>, ratio: &Word, goal: u32) -> bool {
    let (rx, y) = center(ratio);
    if rx < px(f, 260) || y < px(f, 575) {
        return false;
    }
    let mut title: Vec<_> = f
        .words
        .iter()
        .filter(|w| {
            if !valid(f, w) {
                return false;
            }
            let (_, cy) = center(w);
            w.x < ratio.x && w.x >= px(f, 28) && cy.abs_diff(y) <= px(f, 18)
        })
        .collect();
    if title.is_empty() || title.len() > 12 {
        return false;
    }
    title.sort_by_key(|w| w.x);
    if title[0].x > px(f, 105) {
        return false;
    }
    let row = title
        .into_iter()
        .map(|w| w.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    matches!(
        (row.as_str(), goal),
        ("plunder another's covert operation 1 times", 1)
            | ("defeat elite blight 1 times", 1)
            | ("donate to alliance tech 20 times", 20)
            | ("gather 20000 grain", 20_000)
    )
}
fn green(p: Option<[u8; 3]>) -> bool {
    matches!(p, Some([r,g,b]) if (80..=165).contains(&r) && (142..=220).contains(&g)
        && (24..=100).contains(&b) && g.saturating_sub(r)>=38 && r.saturating_sub(b)>=33)
}
fn ink(p: Option<[u8; 3]>) -> bool {
    matches!(p,Some([r,g,b]) if r.min(g).min(b)>209 && r.max(g).max(b)-r.min(g).min(b)<35)
}

#[derive(Default, Clone, Copy)]
struct Stroke {
    left: u32,
    right: u32,
    top: u32,
    bottom: u32,
}

fn button(f: &Frame<'_>, row_y: u32) -> Option<Target> {
    // All pixel probes are relative to the OCR-located task row; never return
    // a position merely because it's where a button ought to be.
    let ey = row_y.checked_add(px(f, 107))?;
    let top = ey.checked_sub(px(f, 33))?;
    let end = ey.checked_add(px(f, 33))?;
    if end >= f.height {
        return None;
    }
    for x in [706, 727, 886, 910] {
        for y in [ey - px(f, 14), ey, ey + px(f, 14)] {
            if !green(f.pixel(px(f, x), y)) {
                return None;
            }
        }
    }
    let (left, right) = (px(f, 735), px(f, 888));
    let mut strokes = [Stroke::default(); 5];
    let mut n = 0usize;
    let mut started = false;
    for x in left..=right {
        let mut first = end + 1;
        let mut last = top;
        for y in top..=end {
            if ink(f.pixel(x, y)) {
                first = first.min(y);
                last = last.max(y);
            }
        }
        if first > end {
            started = false;
            continue;
        }
        if !started {
            if n == 5 {
                return None;
            }
            strokes[n] = Stroke {
                left: x,
                right: x,
                top: first,
                bottom: last,
            };
            n += 1;
            started = true;
        }
        let s = &mut strokes[n - 1];
        s.right = x;
        s.top = s.top.min(first);
        s.bottom = s.bottom.max(last);
    }
    if n != 5 {
        return None;
    }
    let [c, l, a, i, m] = strokes;
    let widths = [
        (c, 15, 28),
        (l, 5, 14),
        (a, 13, 26),
        (i, 3, 14),
        (m, 26, 40),
    ];
    if widths
        .iter()
        .any(|(s, min, max)| !(px(f, *min)..=px(f, *max)).contains(&(s.right - s.left + 1)))
    {
        return None;
    }
    let heights = [
        (c, 21, 34),
        (l, 22, 36),
        (a, 14, 26),
        (i, 23, 37),
        (m, 14, 27),
    ];
    if heights
        .iter()
        .any(|(s, min, max)| !(px(f, *min)..=px(f, *max)).contains(&(s.bottom - s.top + 1)))
    {
        return None;
    }
    if strokes
        .windows(2)
        .any(|p| p[1].left - p[0].right - 1 > px(f, 12))
    {
        return None;
    }
    if strokes
        .iter()
        .any(|s| s.bottom.abs_diff(c.bottom) > px(f, 5))
        || a.top < c.top + px(f, 4)
        || m.top.abs_diff(a.top) > px(f, 4)
        || i.top + px(f, 5) > a.top
    {
        return None;
    }
    // Distinguish the glyphs from similarly sized five-letter controls. At
    // mid-height C is open to the right, a has a counter, and m has three legs.
    let runs = |s: Stroke, fraction: u32| {
        let y = s.top + ((s.bottom - s.top) * fraction / 100);
        let mut count = 0;
        let mut prev = false;
        for x in s.left..=s.right {
            let on = ink(f.pixel(x, y));
            if on && !prev {
                count += 1;
            }
            prev = on;
        }
        count
    };
    if runs(c, 50) != 1
        || runs(a, 70) != 2
        || runs(m, 60) != 3
        || runs(l, 50) != 1
        || ink(f.pixel(
            c.left + (c.right - c.left) * 75 / 100,
            c.top + (c.bottom - c.top) / 2,
        ))
    {
        return None;
    }
    // A dotted i has exactly two nonempty horizontal bands.
    let mut bands = 0;
    let mut in_band = false;
    for y in i.top..=i.bottom {
        let on = (i.left..=i.right).any(|x| ink(f.pixel(x, y)));
        if on && !in_band {
            bands += 1;
        }
        in_band = on;
    }
    if bands != 2 {
        return None;
    }
    let x = (c.left + m.right) / 2;
    if !(px(f, 794)..=px(f, 824)).contains(&x) {
        return None;
    }
    Some(Target {
        x,
        y: (i.top + c.bottom) / 2,
        label: "Claim · награда за выполненное задание",
    })
}

/// Independent geometry guard. A floating rectangular plate can obscure a
/// different row while the target button itself stays visible. Never rely on
/// recognizing a payment message in the chosen OCR language. Daily's own
/// task cards extend almost to both edges of the screen; the normal broad
/// progress bar is short. A substantial centered flat plate with contrasting
/// margins, independently sustained vertical edges, and room around both
/// edges is inconsistent with the observed no-dialog Daily layout.
fn floating_plate(f: &Frame<'_>) -> bool {
    fn difference(a: [u8; 3], b: [u8; 3]) -> u8 {
        a.into_iter()
            .zip(b)
            .map(|(a, b)| a.abs_diff(b))
            .max()
            .unwrap_or(0)
    }
    let step = (f.width / 180).max(1);
    let mid = f.width / 2;
    let mut tracks: Vec<(u32, u32, u32, u32)> = Vec::new(); // left,right,last y,support
    for y in (px(f, 235)..f.height.saturating_sub(px(f, 35))).step_by(step as usize) {
        tracks.retain(|t| y.saturating_sub(t.2) <= px(f, 55));
        let Some(c) = f.pixel(mid, y) else {
            return true;
        };
        let (mut left, mut right) = (mid, mid);
        while left >= step
            && f.pixel(left - step, y)
                .is_some_and(|p| difference(p, c) <= 12)
        {
            left -= step;
        }
        while right + step < f.width
            && f.pixel(right + step, y)
                .is_some_and(|p| difference(p, c) <= 12)
        {
            right += step;
        }
        if right - left < px(f, 300)
            || right - left > px(f, 870)
            || left < px(f, 58)
            || right > px(f, 942)
        {
            continue;
        }
        // Require independent contrasts at both plate edges and both outer
        // margins; ordinary row cards fill screen width and use the tone at
        // the unobstructed side gutters.
        let probes = [
            left.saturating_sub(step * 3),
            right.saturating_add(step * 3).min(f.width - 1),
            px(f, 30),
            px(f, 965),
        ];
        if !probes
            .into_iter()
            .all(|x| f.pixel(x, y).is_some_and(|p| difference(p, c) >= 27))
        {
            continue;
        }
        if let Some(t) = tracks
            .iter_mut()
            .find(|t| t.0.abs_diff(left) <= px(f, 25) && t.1.abs_diff(right) <= px(f, 25))
        {
            t.2 = y;
            t.3 += step;
            if t.3 >= px(f, 122) {
                return true;
            }
        } else {
            tracks.push((left, right, y, step));
        }
    }
    false
}

pub fn inspect(f: &Frame<'_>) -> Option<Finding> {
    if !(400..=1600).contains(&f.width)
        || f.height < f.width * 3 / 2
        || f.height > f.width * 5 / 2
        || f.rgba.len() != f.width as usize * f.height as usize * 4
        || f.words.len() > 1024
        || !header(f)
    {
        return None;
    }
    let held = floating_plate(f)
        || f.words.iter().any(|w| {
            w.confidence.is_finite()
                && w.confidence >= 40.0
                && (w.text.contains(['$', '€', '£', '¥'])
                    || matches!(
                        w.text.to_ascii_lowercase().as_str(),
                        "buy"
                            | "purchase"
                            | "price"
                            | "confirm"
                            | "shop"
                            | "offer"
                            | "claimed"
                            | "upgrade"
                            | "payment"
                            | "cancel"
                            | "unlock"
                            | "vip"
                    ))
        });
    if held {
        return Some(Finding {
            measurement:None,
            scene: SCENE,
            detail: "Возможное окно подтверждения или покупки: без действий.",
            target: None,
        });
    }
    let mut marked: Vec<_> = f
        .words
        .iter()
        .filter_map(|w| {
            if !valid(f, w) {
                return None;
            }
            let goal = complete_ratio(&w.text)?;
            known_completed_row(f, w, goal).then_some(center(w).1)
        })
        .collect();
    marked.sort_unstable();
    for row in marked.iter().copied() {
        // Duplicate overlapping detections are ambiguous. Distinct completed
        // rows are fine; only propose the first qualified visible row.
        if marked
            .iter()
            .filter(|&&other| row.abs_diff(other) <= px(f, 30))
            .count()
            != 1
        {
            continue;
        }
        if let Some(target) = button(f, row) {
            return Some(Finding {
                measurement:None,
                scene: SCENE,
                detail: READY,
                target: Some(target),
            });
        }
    }
    Some(Finding {
        measurement:None,
        scene: SCENE,
        detail: VIEW,
        target: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn word(s: &str, x: u32, y: u32, w: u32, h: u32) -> Word {
        Word {
            text: s.to_owned(),
            x,
            y,
            w,
            h,
            confidence: 95.0,
        }
    }
    // Deliberately original rectangles + bars, not copied screenshots or art.
    fn rect(img: &mut [u8], x: u32, y: u32, w: u32, h: u32, color: [u8; 3]) {
        for yy in y..y + h {
            for xx in x..x + w {
                let at = ((yy * 548 + xx) * 4) as usize;
                img[at..at + 3].copy_from_slice(&color);
            }
        }
    }
    fn sample() -> (Vec<u8>, Vec<Word>) {
        let mut pixels = vec![255; 548 * 966 * 4];
        rect(&mut pixels, 0, 55, 274, 62, [66, 81, 98]);
        rect(&mut pixels, 275, 55, 273, 62, [197, 205, 211]);
        rect(&mut pixels, 372, 414, 143, 50, [115, 181, 57]);
        let white = [240; 3];
        for (x, y, w, h) in [
            (414, 431, 11, 15),
            (427, 430, 5, 16),
            (434, 435, 10, 11),
            (448, 429, 4, 4),
            (449, 435, 2, 11),
            (455, 435, 18, 11),
        ] {
            rect(&mut pixels, x, y, w, h, white);
        }
        // Carve counters/openings of three original block glyphs.
        for (x, y, w, h) in [
            (418, 435, 7, 6),
            (437, 441, 4, 3),
            (458, 438, 4, 7),
            (466, 438, 4, 7),
        ] {
            rect(&mut pixels, x, y, w, h, [115, 181, 57]);
        }
        let words = vec![
            word("Daily", 92, 15, 70, 26),
            word("Quests", 171, 17, 92, 23),
            word("Main", 121, 84, 47, 16),
            word("Daily", 384, 81, 55, 23),
            word("Defeat", 35, 369, 62, 20),
            word("Elite", 101, 369, 39, 20),
            word("Blight", 146, 369, 54, 20),
            word("1", 206, 369, 7, 20),
            word("times", 220, 369, 51, 20),
            word("(1/1)", 277, 369, 49, 20),
        ];
        (pixels, words)
    }
    fn has(img: &[u8], words: &[Word]) -> bool {
        inspect(&Frame {
            width: 548,
            height: 966,
            rgba: img,
            words,
        })
        .and_then(|v| v.target)
        .is_some()
    }
    #[test]
    fn completed_known_row_and_label_shape() {
        let (img, words) = sample();
        assert!(has(&img, &words));
    }
    #[test]
    fn confirmation_or_underfilled_row_does_not_target() {
        let (img, mut words) = sample();
        words.last_mut().unwrap().text = "(0/1)".to_owned();
        assert!(!has(&img, &words));
        words.last_mut().unwrap().text = "(1/1)".to_owned();
        words.push(word("Buy", 200, 450, 40, 20));
        assert!(!has(&img, &words));
    }
    #[test]
    fn uncertain_or_duplicate_observations_do_not_target() {
        let (img, mut words) = sample();
        words.last_mut().unwrap().confidence = 50.0;
        assert!(!has(&img, &words));
        words.last_mut().unwrap().confidence = 96.0;
        words.push(word("(1/1)", 277, 369, 49, 20));
        assert!(!has(&img, &words));
    }
    #[test]
    fn unrecognized_or_obscured_button_or_inactive_tab_does_not_target() {
        let (mut img, words) = sample();
        rect(&mut img, 448, 429, 4, 4, [115, 181, 57]);
        assert!(!has(&img, &words));
        let (mut img, words) = sample();
        rect(&mut img, 372, 414, 143, 50, [48, 129, 212]);
        assert!(!has(&img, &words));
        let (mut img, words) = sample();
        rect(&mut img, 275, 55, 273, 62, [66, 81, 98]);
        assert!(!has(&img, &words));
    }
    #[test]
    fn foreign_or_unreadable_dialog_away_from_candidate_blocks_all_rows() {
        for color in [[35, 37, 56], [198, 198, 198]] {
            let (mut img, words) = sample();
            // The original candidate itself is untouched. Model a floating
            // plate at a different vertical position / unknown OCR language.
            rect(&mut img, 115, 235, 310, 160, color);
            assert!(!has(&img, &words));
        }
    }
    #[test]
    fn crop_without_header_or_wrong_task_does_not_target() {
        let (img, mut words) = sample();
        words[4].text = "Purchase".to_owned();
        assert!(!has(&img, &words));
        assert!(inspect(&Frame {
            width: 548,
            height: 966,
            rgba: &img,
            words: &words[2..]
        })
        .is_none());
    }
    #[test]
    fn only_positive_canonical_complete_ratios() {
        assert_eq!(complete_ratio("(20,000/20,000)"), Some(20_000));
        for s in [
            "(1/2)",
            "(0/0)",
            "0/1",
            "(2,00/2,00)",
            "(01/01)",
            "(1.0/1.0)",
            "(-1/-1)",
        ] {
            assert_eq!(complete_ratio(s), None);
        }
    }
}
