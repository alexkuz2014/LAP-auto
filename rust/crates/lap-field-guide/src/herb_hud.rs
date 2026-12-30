//! Read-only inventory HUD. A compact amount is approximate and has no receipt semantics.
use crate::{Finding, Frame, Word};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CompactAmount {
    digits: u32,
    decimal_places: u8,
    multiplier: u32,
}
impl CompactAmount {
    /// A compact HUD display, *not* an exact integer balance.
    pub fn display(self) -> String {
        let suffix = match self.multiplier {
            1000 => "K",
            1000000 => "M",
            1000000000 => "B",
            _ => "",
        };
        let div = 10u32.pow(self.decimal_places as u32);
        if self.decimal_places == 0 {
            format!("{}{}", self.digits, suffix)
        } else {
            format!(
                "{}.{:0width$}{}",
                self.digits / div,
                self.digits % div,
                suffix,
                width = self.decimal_places as usize
            )
        }
    }
}
fn number(s: &str) -> Option<CompactAmount> {
    let s = s.trim();
    let mut chars = s.chars();
    let unit = chars.next_back()?;
    let multiplier = match unit {
        'K' | 'k' | 'К' | 'к' => 1_000,
        'M' | 'm' | 'М' | 'м' => 1_000_000,
        'B' | 'b' => 1_000_000_000,
        _ => return None,
    };
    let text = chars.as_str();
    let mut it = text.split(['.', ',']);
    let whole = it.next()?;
    let fract = it.next();
    if whole.len() > 3
        || whole.is_empty()
        || whole.len() > 1 && whole.starts_with('0')
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || it.next().is_some()
    {
        return None;
    }
    if fract.is_some_and(|p| p.is_empty() || p.len() > 2 || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let dec = fract.unwrap_or("");
    let value = format!("{whole}{dec}").parse::<u32>().ok()?;
    Some(CompactAmount {
        digits: value,
        decimal_places: dec.len() as u8,
        multiplier,
    })
}
fn city(f: &Frame<'_>) -> bool {
    let at = |ys: u32, names: &[&str]| {
        f.words.iter().any(|w| {
            w.confidence >= 65.
                && w.x > f.width * 3 / 4
                && w.y > f.height * ys / 100
                && names.iter().any(|s| {
                    w.text
                        .trim_matches(|c: char| !c.is_alphabetic())
                        .to_lowercase()
                        == *s
                })
        })
    };
    at(88, &["мир", "world"])
        && at(65, &["почта", "mail", "сумка", "bag"])
        && !f.words.iter().any(|w| {
            w.confidence >= 50.
                && matches!(
                    w.text.to_lowercase().as_str(),
                    "купить" | "купите" | "checkout" | "purchase" | "confirm" | "buy"
                )
        })
}
fn leaf([r, g, b]: [u8; 3]) -> bool {
    g >= 123 && g > r.saturating_add(17) && g > b.saturating_add(46)
}
fn grain([r, g, b]: [u8; 3]) -> bool {
    r >= 165 && g >= 116 && r > g.saturating_add(12) && g > b.saturating_add(47)
}
fn timber([r, g, b]: [u8; 3]) -> bool {
    r > 120 && r > g.saturating_add(24) && g > b.saturating_add(14)
}
/// Check a coloured icon immediately left of a compact counter on a dark HUD.
/// All distances derive from the measured amount and the current frame width.
fn match_colour(
    f: &Frame<'_>,
    left: u32,
    right: u32,
    top: u32,
    bottom: u32,
    pred: fn([u8; 3]) -> bool,
) -> u32 {
    (top..bottom.min(f.height))
        .map(|y| {
            (left..right.min(f.width))
                .filter(|x| f.pixel(*x, y).is_some_and(pred))
                .count() as u32
        })
        .sum()
}
fn evidence<'a>(f: &Frame<'a>) -> Option<(&'a Word, CompactAmount)> {
    if !f.valid()
        || f.width < 240
        || f.height < f.width * 4 / 3
        || f.height > 3 * f.width
        || !city(f)
        || crate::resources::blocking_modal(f)
    {
        return None;
    }
    let w = f.width;
    let plausible: Vec<_> = f
        .words
        .iter()
        .filter_map(|n| {
            let v = number(&n.text)?;
            if n.confidence < 15.
                || n.x < w * 42 / 100
                || n.x > w * 77 / 100
                || n.y + n.h > f.height / 18
                || n.h > w / 22
                || n.w < w / 28
                || n.w > w / 6
            {
                return None;
            }
            Some((n, v))
        })
        .take(5)
        .collect();
    if plausible.len() > 4 {
        return None;
    }
    let mut candidates = plausible.into_iter().filter_map(|(n, v)| {
        let y = (n.y + n.h / 2).max(1);
        let top = y.saturating_sub(w / 45);
        let bot = (y + w / 45).min(f.height);
        let x = n.x;
        let count_min = (w / 100).max(2).pow(2);
        // Verify all three independently coloured icons in the same HUD band.
        // Two plausible layouts have slightly different inter-icon gaps.
        let green = match_colour(f, x.saturating_sub(w * 65 / 1000), x, top, bot, leaf);
        if green < count_min * 2 {
            return None;
        }
        let aligned = (14..=22).any(|s| {
            let gap = w * s / 100;
            let l = x.saturating_sub(w / 40);
            let strip =
                |at: u32, p| match_colour(f, at.saturating_sub(w / 34), at + w / 34, top, bot, p);
            strip(l.saturating_sub(gap), timber) > count_min * 2
                && strip(l.saturating_sub(2 * gap), grain) > count_min * 2
        });
        if !aligned {
            return None;
        }
        let (mut dark, mut bright) = (0u32, 0u32);
        for yy in n.y..n.y + n.h {
            for xx in n.x..n.x + n.w {
                let [r, g, b] = f.pixel(xx, yy)?;
                if r.max(g).max(b) < 105 {
                    dark += 1;
                }
                if r.min(g).min(b) > 162 && r.abs_diff(g) < 35 && g.abs_diff(b) < 35 {
                    bright += 1;
                }
            }
        }
        let area = n.w * n.h;
        (dark * 100 > area * 8 && bright * 100 > area * 8).then_some((n, v))
    });
    let candidate = candidates.next()?;
    candidates.next().is_none().then_some(candidate)
}
pub fn inspect(f: &Frame<'_>) -> Option<Finding> {
    let (word, value) = evidence(f)?;
    Some(Finding {
        scene: "Город · запас травы",
        detail: "В верхней строке рядом с зелёными листьями показан запас травы. Это уже имеющийся запас, не продукция цветника; цели сбора нет.",
        measurement: (word.confidence >= 80.).then_some(crate::Measurement::HerbHud(value)),
        target: None,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compact_numbers_do_not_grow_precision() {
        for s in ["85.2M", "85,2м", "23K", "1.05B"] {
            assert!(number(s).is_some());
        }
        assert_eq!(number("85,2м").unwrap().display(), "85.2M");
        assert_eq!(number("1.05B").unwrap().display(), "1.05B");
        for bad in [
            "8852", "88..2M", "-1K", "1.0MМ", "M", "1.M", "2,34.8K", "1.777B",
        ] {
            assert!(number(bad).is_none(), "{}", bad);
        }
    }
    #[test]
    fn city_strip_is_never_an_action_and_low_confidence_is_not_a_balance() {
        let (width, height) = (400u32, 700u32);
        let mut p = vec![0; width as usize * height as usize * 4];
        p.chunks_exact_mut(4)
            .for_each(|c| c.copy_from_slice(&[42, 47, 51, 255]));
        let rect = |p: &mut [u8], x0: u32, y0: u32, w: u32, h: u32, c: [u8; 3]| {
            for y in y0..y0 + h {
                for x in x0..x0 + w {
                    let i = ((y * width + x) * 4) as usize;
                    p[i..i + 3].copy_from_slice(&c);
                }
            }
        };
        rect(&mut p, 55, 7, 13, 16, [216, 163, 71]);
        rect(&mut p, 127, 7, 13, 16, [150, 99, 51]);
        rect(&mut p, 198, 7, 13, 16, [94, 166, 63]);
        rect(&mut p, 216, 12, 16, 6, [229, 231, 228]);
        let word = |x, y, w, h, t: &str| Word {
            x,
            y,
            w,
            h,
            text: t.into(),
            confidence: 92.,
        };
        let mut ws = vec![
            word(344, 648, 49, 20, "Мир"),
            word(342, 530, 48, 17, "Почта"),
            word(216, 10, 31, 11, "85.2M"),
        ];
        let run = |p: &[u8], ws: &[Word]| {
            let f = Frame {
                width,
                height,
                rgba: p,
                words: ws,
            };
            let result = inspect(&f);
            (
                result,
                result.and_then(|r| match r.measurement {
                    Some(crate::Measurement::HerbHud(n)) => Some(n),
                    _ => None,
                }),
            )
        };
        assert_eq!(run(&p, &ws).0.unwrap().target, None);
        assert_eq!(run(&p, &ws).1.unwrap().display(), "85.2M");
        ws[2].confidence = 29.;
        assert!(run(&p, &ws).0.is_some());
        assert_eq!(run(&p, &ws).1, None);
        ws.push(ws[2].clone());
        assert_eq!(run(&p, &ws).0, None);
        ws.pop();
        ws.push(word(120, 250, 66, 21, "Buy"));
        assert_eq!(run(&p, &ws).0, None);
        ws.pop();
        rect(&mut p, 198, 7, 13, 16, [80, 90, 120]);
        assert_eq!(run(&p, &ws).0, None);
    }
    #[test]
    fn no_number_or_action_without_city_context() {
        let p = vec![240; 400 * 700 * 4];
        let f = Frame {
            width: 400,
            height: 700,
            rgba: &p,
            words: &[],
        };
        assert!(inspect(&f).is_none());
    }
}
