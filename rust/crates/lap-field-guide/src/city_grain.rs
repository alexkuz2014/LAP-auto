//! Read-only town grain observation. A balance icon, wheat field or gold circle alone is not stock.
//! No fixed tap positions, timings, saved images, actions or implied collection receipts.
use crate::{Finding, Frame, Target};

type Rgb = [u8; 3];
fn wheat([r, g, b]: Rgb) -> bool {
    r >= 149 && g >= 92 && i16::from(r) - i16::from(g) > 21 && i16::from(g) - i16::from(b) > 42
}
fn straw([r, g, b]: Rgb) -> bool {
    (85..=179).contains(&r)
        && (71..=158).contains(&g)
        && i16::from(r) - i16::from(g) >= 7
        && i16::from(r) - i16::from(g) < 39
        && i16::from(g) - i16::from(b) > 31
}
fn neutral([r, g, b]: Rgb) -> bool {
    r.min(g).min(b) > 146 && r.max(g).max(b) - r.min(g).min(b) < 37
}
fn green([r, g, b]: Rgb) -> bool {
    g > 144 && g > r.saturating_add(19) && g > b.saturating_add(28)
}
fn amber([r, g, b]: Rgb) -> bool {
    r > 181 && g > 147 && g > b.saturating_add(48) && (12..=65).contains(&r.saturating_sub(g))
}

fn hud_pixels(f: &Frame<'_>) -> bool {
    // Coloured cards at the foot of the left rail and the folded map at the foot
    // of the right rail are independent of the farm and OCR. No artwork matching.
    let scan = |xr: std::ops::Range<u32>, yr: std::ops::Range<u32>, pred: fn(Rgb) -> bool| {
        let mut yes = 0u32;
        let mut total = 0u32;
        let s = f.width.div_ceil(480).max(1) as usize;
        for y in yr.step_by(s) {
            for x in xr.clone().step_by(s) {
                total += 1;
                yes += u32::from(f.pixel(x, y).is_some_and(pred));
            }
        }
        (yes, total.max(1))
    };
    let xr = f.width / 50..f.width / 5;
    let yr = f.height * 89 / 100..f.height * 98 / 100;
    let (a, t) = scan(xr.clone(), yr.clone(), |[r, g, b]| {
        b > 105 && r > 84 && g.saturating_add(28) < b && g.saturating_add(11) < r
    });
    let (b, _) = scan(xr, yr, |[r, g, b]| {
        r > 180 && g > 122 && b.saturating_add(54) < g
    });
    let (c, u) = scan(
        f.width * 78 / 100..f.width * 97 / 100,
        f.height * 88 / 100..f.height * 98 / 100,
        |[r, g, b]| g > 111 && r.saturating_add(18) < g && b.saturating_add(21) < g,
    );
    let (d, _) = scan(
        f.width * 78 / 100..f.width * 97 / 100,
        f.height * 88 / 100..f.height * 98 / 100,
        |[r, g, b]| r > 175 && g > 125 && b.saturating_add(57) < g,
    );
    a * 200 >= t && b * 25 >= t && c * 100 >= u && d * 35 >= u
}
fn known_menu(f: &Frame<'_>) -> bool {
    f.words.iter().any(|w| {
        if !(40.0..=100.0).contains(&w.confidence) {
            return false;
        }
        let s = w
            .text
            .trim_matches(|c: char| !c.is_alphabetic())
            .to_lowercase();
        let x = w.x.saturating_add(w.w / 2);
        let y = w.y.saturating_add(w.h / 2);
        (matches!(s.as_str(), "hero" | "герой") && x < f.width / 5 && y > f.height * 87 / 100)
            || (matches!(s.as_str(), "world" | "мир")
                && x > f.width * 73 / 100
                && y > f.height * 88 / 100)
            || (matches!(
                s.as_str(),
                "mail" | "почта" | "bag" | "сумка" | "альянс" | "alliance"
            ) && x > f.width * 78 / 100
                && y > f.height * 65 / 100)
    })
}
fn blocked(f: &Frame<'_>) -> bool {
    f.words.iter().any(|w| {
        let x = w.x.saturating_add(w.w / 2);
        let y = w.y.saturating_add(w.h / 2);
        x > f.width / 7
            && x < f.width * 6 / 7
            && y > f.height / 6
            && y < f.height * 84 / 100
            && w.confidence >= 40.
            && matches!(
                w.text
                    .trim_matches(|c: char| !c.is_alphabetic())
                    .to_lowercase()
                    .as_str(),
                "buy"
                    | "purchase"
                    | "confirm"
                    | "cancel"
                    | "checkout"
                    | "login"
                    | "password"
                    | "instant"
                    | "купить"
                    | "купите"
                    | "покупка"
                    | "отмена"
                    | "подтвердить"
                    | "оплатить"
                    | "пароль"
            )
    }) || crate::resources::detect_plate(f, false)
}

// A wheat head has warm kernels and an amber/brown centre vein; a growing
// stock bubble can be green/pearl or gold. White quantity underneath and a
// separate straw patch below/right distinguish it from the currency bar.
// All sampling is relative to each hypothesised centre and radius.
fn shape(f: &Frame<'_>, x: u32, y: u32, r: u32) -> Option<u32> {
    let get = |xx: i32, yy: i32| -> Rgb {
        let px = x as i32 + (xx * r as i32).div_euclid(16);
        let py = y as i32 + (yy * r as i32).div_euclid(16);
        f.pixel(px as u32, py as u32).unwrap_or_default()
    };
    if !wheat(get(-3, -2)) || !wheat(get(0, -4)) {
        return None;
    }
    let side = [(-12, -4), (-12, 0), (-13, 2), (11, -4), (12, -1), (10, -7)];
    let partial = side[..3]
        .iter()
        .filter(|&&(dx, dy)| neutral(get(dx, dy)))
        .count()
        >= 2
        && side[3..]
            .iter()
            .filter(|&&(dx, dy)| green(get(dx, dy)))
            .count()
            >= 2;
    let full = side.iter().filter(|&&(dx, dy)| amber(get(dx, dy))).count() >= 5;
    if !(partial || full) {
        return None;
    }
    let mut lo = 255;
    let mut hi = 0;
    for yy in [-6, -3, 0, 3] {
        for xx in [-5, -2, 1, 4] {
            let p = get(xx, yy);
            if wheat(p) {
                lo = lo.min(p[1]);
                hi = hi.max(p[1]);
            }
        }
    }
    if hi.saturating_sub(lo) < 47 {
        return None;
    }
    let mut letters = 0;
    for yy in [8, 10, 12, 14, 16] {
        for xx in [-12, -9, -6, -3, 0, 3, 6, 9, 12] {
            if neutral(get(xx, yy)) {
                letters += 1;
            }
        }
    }
    if letters < 7 {
        return None;
    }
    let mut field = 0;
    let mut low = 255;
    let mut high = 0;
    for yy in [19, 23, 27, 31, 35] {
        for xx in [12, 16, 20, 24, 28, 32] {
            let p = get(xx, yy);
            if straw(p) {
                field += 1;
                low = low.min(p[1]);
                high = high.max(p[1]);
            }
        }
    }
    if field < 13 || high - low < 16 {
        return None;
    }
    // A shed beside the plants has a brown, low-saturation roof, not another
    // wheat badge. This stops duplicated inventory icons being counted as farms.
    let mut roof = 0;
    for yy in [23, 26, 29, 32] {
        for xx in [-10, -6, -2, 2] {
            let [r, g, b] = get(xx, yy);
            if (58..=169).contains(&r)
                && (9..=48).contains(&r.saturating_sub(g))
                && (2..=30).contains(&g.saturating_sub(b))
            {
                roof += 1;
            }
        }
    }
    (roof >= 6).then_some(field + letters + roof)
}

pub fn inspect(f: &Frame<'_>) -> Option<Finding> {
    let (w, h) = (f.width, f.height);
    if !(240..=4096).contains(&w)
        || h <= w
        || h > 4096
        || h * 3 < w * 4
        || h > w * 3
        || f.rgba.len() != w as usize * h as usize * 4
        || !known_menu(f)
        || !hud_pixels(f)
        || blocked(f)
    {
        return None;
    }
    let stride = w.div_ceil(550).max(1) as usize;
    let mut best: Option<(u32, u32, u32)> = None;
    for y in (h * 3 / 100..h * 82 / 100).step_by(stride) {
        for x in (w * 12 / 100..w * 83 / 100).step_by(stride) {
            if !f.pixel(x, y).is_some_and(wheat) {
                continue;
            }
            for ru in [12, 14, 16, 18, 20, 22] {
                let rad = ((w * ru + 280) / 560).max(4);
                if let Some(score) = shape(f, x, y, rad) {
                    if best.is_none_or(|(s, _, _)| s < score) {
                        best = Some((score, x, y));
                    }
                }
            }
        }
    }
    let (_, x, y) = best?;
    Some(Finding {
        measurement:None,
        scene: "Город · зерно",
        detail: "Над городской фермой видна метка колоса с количеством. Это наблюдение, не подтверждение получения зерна.",
        target: Some(Target {
            x,
            y,
            label: "Метка зерна",
        }),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::Word;
    const W: u32 = 360;
    const H: u32 = 640;
    struct Card {
        v: Vec<u8>,
        words: Vec<Word>,
    }
    impl Card {
        fn new() -> Self {
            let mut s = Self {
                v: [43, 58, 43, 255].repeat((W * H) as usize),
                words: vec![Word {
                    text: "World".to_owned(),
                    x: 305,
                    y: 605,
                    w: 36,
                    h: 15,
                    confidence: 92.0,
                }],
            };
            s.rect(12, 578, 22, 32, [161, 64, 178]);
            s.rect(37, 578, 20, 32, [237, 175, 63]);
            s.rect(291, 578, 18, 30, [72, 164, 92]);
            s.rect(312, 578, 17, 28, [244, 188, 61]);
            s
        }
        fn rect(&mut self, x: u32, y: u32, w: u32, h: u32, p: Rgb) {
            for yy in y..y + h {
                for xx in x..x + w {
                    let i = ((yy * W + xx) * 4) as usize;
                    self.v[i..i + 3].copy_from_slice(&p)
                }
            }
        }
        fn farm(&mut self, x: u32, y: u32, partial: bool) {
            // Abstract blocks, not a game image. Draw detached context, glyph
            // shading, a quantity strip, and an independent two-tone field.
            self.rect(x - 10, y - 9, 21, 17, [227, 186, 100]);
            if partial {
                self.rect(x - 10, y - 9, 6, 16, [195, 195, 181]);
                self.rect(x + 4, y - 8, 6, 15, [104, 209, 94]);
            }
            self.rect(x - 4, y - 5, 8, 9, [205, 150, 60]);
            self.rect(x - 3, y - 4, 2, 7, [173, 104, 34]);
            self.rect(x, y - 4, 2, 7, [240, 199, 90]);
            for i in [0, 4, 8, 12, 16] {
                self.rect(x - 9 + i, y + 5, 3, 5, [233, 231, 228]);
            }
            self.rect(x + 6, y + 11, 17, 12, [152, 133, 78]);
            for i in [0, 4, 8, 12] {
                self.rect(x + 6 + i, y + 11, 2, 12, [100, 85, 42]);
            }
            self.rect(x - 8, y + 13, 11, 8, [117, 96, 79]);
        }
        fn find(&self) -> Option<Finding> {
            inspect(&Frame {
                width: W,
                height: H,
                rgba: &self.v,
                words: &self.words,
            })
        }
    }
    #[test]
    fn both_stock_badges_are_observed_relative_to_the_field() {
        for partial in [true, false] {
            for (x, y) in [(112, 94), (205, 301)] {
                let mut s = Card::new();
                s.farm(x, y, partial);
                let t = s.find().unwrap().target.unwrap();
                assert!(t.x.abs_diff(x) < 6 && t.y.abs_diff(y) < 6);
            }
        }
    }
    #[test]
    fn mixed_city_requires_focus_and_keeps_each_producer_distinct() {
        use crate::{inspect_focused, Focus};
        let mut s = Card::new();
        s.farm(110, 150, false);
        // Original second producer glyph, scaled for this synthetic 360px frame.
        let (cx, cy) = (240_i32, 260_i32);
        for y in -10_i32..=10 {
            for x in -10_i32..=10 {
                let (dx, dy) = (x * 16 / 10, y * 16 / 10);
                if dx * dx + dy * dy >= 250 { continue; }
                let c = if dy >= 8 { [210,208,210] }
                    else if dy <= -6 && dx < -3 { [198,197,196] }
                    else if dx < -2 && (-1..6).contains(&dy) { [211,209,145] }
                    else if dx >= 4 && dy >= 1 { [90,188,77] }
                    else { [147,103,71] };
                s.rect((cx+x) as u32, (cy+y) as u32, 1, 1, c);
            }
        }
        for (text, x, y, w) in [("Lumberyard", 210, 292, 60), ("Mail", 300, 490, 36)] {
            s.words.push(Word { text:text.into(), x, y, w, h:12, confidence:92.0 });
        }
        let f = Frame { width:W, height:H, rgba:&s.v, words:&s.words };
        let ambiguous = inspect_focused(&f, Focus::Any).unwrap();
        assert_eq!(ambiguous.scene, "Город: несколько видов продукции");
        assert!(ambiguous.target.is_none());
        let grain = inspect_focused(&f, Focus::Grain).unwrap().target.unwrap();
        let timber = inspect_focused(&f, Focus::Timber).unwrap().target.unwrap();
        assert!(grain.x.abs_diff(110) < 6 && grain.y.abs_diff(150) < 6);
        assert!(timber.x.abs_diff(240) < 6 && timber.y.abs_diff(260) < 6);
    }
    #[test]
    fn top_balance_or_field_without_badge_is_not_stock() {
        let mut s = Card::new();
        s.farm(110, 90, false);
        s.rect(95, 77, 32, 28, [43, 58, 43]);
        assert!(s.find().is_none());
        s.farm(110, 90, false);
        s.rect(110, 101, 28, 21, [43, 58, 43]);
        assert!(s.find().is_none());
    }
    #[test]
    fn city_chrome_and_foreign_overlays_are_independent_gates() {
        let mut s = Card::new();
        s.farm(110, 90, false);
        s.rect(291, 578, 40, 30, [43, 58, 43]);
        assert!(s.find().is_none());
        let mut s = Card::new();
        s.farm(110, 90, false);
        s.words.clear();
        assert!(s.find().is_none());
        let mut s = Card::new();
        s.farm(110, 90, false);
        s.rect(35, 210, 290, 210, [223, 218, 191]);
        assert!(s.find().is_none());
        let mut s = Card::new();
        s.farm(110, 90, false);
        s.words.push(Word {
            text: "Купить".into(),
            x: 93,
            y: 251,
            w: 74,
            h: 22,
            confidence: 93.,
        });
        assert!(s.find().is_none());
    }
}
