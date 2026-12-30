//! Read-only recognition of accumulated lumber in the town view. No static tap coordinates.
//! Keep gameplay input out of this module: a candidate in one frame is not a receipt.
use crate::{Finding, Frame, Target};

#[derive(Clone, Copy, Debug)]
struct Badge {
    x: u32,
    y: u32,
    r: u32,
}

fn brown([r, g, b]: [u8; 3]) -> bool {
    r > 78 && r > g.saturating_add(20) && g > b.saturating_add(12)
}
fn endgrain([r, g, b]: [u8; 3]) -> bool {
    r > 158 && g > 155 && r.abs_diff(g) < 44 && g > b.saturating_add(36)
}
fn green([r, g, b]: [u8; 3]) -> bool {
    g > 140 && g > r.saturating_add(28) && g > b.saturating_add(42)
}
fn light([r, g, b]: [u8; 3]) -> bool {
    r > 152 && g > 150 && b > 145 && r.abs_diff(g) < 27 && b.abs_diff(g) < 32
}

/// Relative geometry of a log in a green production speech bubble: cut end
/// lower left, diagonal brown bark, green lower right, pale rim, light quantity
/// at the base. Broad color classes rather than a copy of the game's artwork.
fn shape(f: &Frame<'_>, x: u32, y: u32, r: u32) -> bool {
    let point = |dx: i32, dy: i32| {
        let px = (x as i32 + (dx * r as i32) / 16) as u32;
        let py = (y as i32 + (dy * r as i32) / 16) as u32;
        f.pixel(px, py).unwrap_or([0; 3])
    };
    if !brown(point(0, -4)) || !brown(point(4, -4)) || !green(point(8, 4)) {
        return false;
    }
    let votes = |offsets: &[(i32, i32)], pred: fn([u8; 3]) -> bool| {
        offsets
            .iter()
            .filter(|&&(dx, dy)| pred(point(dx, dy)))
            .count()
    };
    votes(&[(-5, 0), (-6, 2), (-4, 3), (-7, 1)], endgrain) >= 3
        && votes(&[(6, 5), (9, 3), (10, 4), (7, 6)], green) >= 3
        && votes(&[(-8, -9), (-6, -11), (-9, -7), (-11, -7)], light) >= 2
        && votes(&[(-10, 11), (-7, 11), (4, 11), (8, 11), (10, 10)], light) >= 2
}

fn badges(f: &Frame<'_>) -> Vec<Badge> {
    let (w, h) = (f.width, f.height);
    if !(240..=4096).contains(&w)
        || h <= w
        || h > 8192
        || h < w * 4 / 3
        || h > w * 3
        || f.rgba.len() != (w as usize) * (h as usize) * 4
    {
        return Vec::new();
    }
    // A scale-limited raster search in the game area, not the top/resource
    // counters or menu rails. Cost is bounded independent of capture DPI.
    let stride = w.div_ceil(480).max(1) as usize;
    let radii = [11, 13, 15, 17, 19, 21, 24].map(|r| (r * w + 296) / 592);
    let mut found: Vec<Badge> = Vec::new();
    for y in (h * 13 / 100..h * 83 / 100).step_by(stride) {
        for x in (w * 12 / 100..w * 87 / 100).step_by(stride) {
            if !f.pixel(x, y).is_some_and(brown) {
                continue;
            }
            if let Some(r) = radii.iter().copied().find(|&r| shape(f, x, y, r)) {
                if found
                    .iter()
                    .all(|b| b.x.abs_diff(x) > b.r.max(r) || b.y.abs_diff(y) > b.r.max(r))
                {
                    found.push(Badge { x, y, r });
                    // A wall of similarly painted objects is not a trusted town scene.
                    if found.len() > 5 {
                        return Vec::new();
                    }
                }
            }
        }
    }
    found
}

// A scene can retain the side HUD and an unobstructed badge BEHIND a modal.
// Detect broad flat centre plates independently of OCR language. Require two
// long, similarly coloured interior scanlines with aligned, contrasting left
// and right edges; a blank sky/flat synthetic ground extending to the frame
// edge does not match. This is intentionally conservative and display-only.
pub(crate) fn blocking_modal(f: &Frame<'_>) -> bool {
    detect_plate(f, true)
}
pub(crate) fn detect_plate(f: &Frame<'_>, dark_only: bool) -> bool {
    let (w, h) = (f.width, f.height);
    if w < 240 || h < 320 || w > 4096 || h > 8192 {
        return false;
    }
    let sx = (w / 220).max(1);
    let sy = (h / 120).max(1);
    let near = |a: [u8; 3], b: [u8; 3], n: u8| a.iter().zip(b).all(|(&x, y)| x.abs_diff(y) <= n);
    let mut previous: Vec<(u32, u32, u32, [u8; 3])> = Vec::new();
    for y in (h / 6..h * 5 / 6).step_by(sy as usize) {
        let mut start = 0;
        let mut colour = f.pixel(0, y).unwrap_or([0; 3]);
        for x in (sx..w).step_by(sx as usize) {
            let at = f.pixel(x, y).unwrap_or([0; 3]);
            if near(at, colour, 12) {
                continue;
            }
            if (!dark_only
                || (u32::from(colour[0]) * 2 + u32::from(colour[1]) * 5 + u32::from(colour[2])
                    < 8 * 136))
                && start > w / 20
                && start < w * 43 / 100
                && x > w * 57 / 100
                && x < w * 95 / 100
                && x - start > w * 34 / 100
            {
                // Both outside samples must visibly differ: excludes sunlit/grass
                // gradients and a single colour transition spanning the viewport.
                let edge = sx * 4;
                let left = f.pixel(start.saturating_sub(edge), y).unwrap_or(colour);
                let right = f.pixel((x + edge).min(w - 1), y).unwrap_or(colour);
                if !near(left, colour, 22) && !near(right, colour, 22) {
                    if previous.iter().any(|&(yy, aa, bb, c)| {
                        (h / 17..=h / 6).contains(&(y - yy))
                            && aa.abs_diff(start) <= sx * 5
                            && bb.abs_diff(x) <= sx * 5
                            && near(c, colour, 15)
                    }) {
                        return true;
                    }
                    previous.push((y, start, x, colour));
                }
            }
            start = x;
            colour = at;
        }
    }
    false
}

fn is_text(s: &str, a: &str, b: &str) -> bool {
    let s = s.trim().to_lowercase();
    s == a || s == b
}

pub fn inspect(f: &Frame<'_>) -> Option<Finding> {
    let badges = badges(f);
    if badges.is_empty() || f.words.len() > 4096 || detect_plate(f, false) {
        return None;
    }
    let valid = |w: &crate::Word| {
        (0.0..=100.0).contains(&w.confidence)
            && w.w > 0
            && w.h > 0
            && w.text.len() <= 100
            && w.x.checked_add(w.w).is_some_and(|x| x <= f.width)
            && w.y.checked_add(w.h).is_some_and(|y| y <= f.height)
    };
    let anchor = |a: &str, b: &str, bottom: u32| {
        f.words.iter().any(|w| {
            valid(w)
                && w.confidence >= 70.0
                && w.x > f.width * 72 / 100
                && w.y > f.height * bottom / 100
                && is_text(&w.text, a, b)
        })
    };
    let modal = f.words.iter().any(|w| {
        if !valid(w)
            || w.confidence < 50.0
            || w.x + w.w / 2 <= f.width / 6
            || w.x + w.w / 2 >= f.width * 5 / 6
            || w.y < f.height / 4
            || w.y > f.height * 83 / 100
        {
            return false;
        }
        let t = w
            .text
            .trim_matches(|c: char| !c.is_alphabetic())
            .to_lowercase();
        matches!(
            t.as_str(),
            "купить"
                | "купите"
                | "подтвердить"
                | "покупка"
                | "ускорить"
                | "оплатить"
                | "buy"
                | "purchase"
                | "confirm"
                | "checkout"
                | "spend"
                | "vip"
        )
    });
    if modal {
        return None;
    }
    let home_hud = anchor("мир", "world", 85) && anchor("почта", "mail", 55);
    if home_hud {
        for b in &badges {
            let below = f.words.iter().any(|w| {
                valid(w)
                    && w.confidence >= 55.0
                    && is_text(&w.text, "лесопилка", "lumberyard")
                    && (w.x + w.w / 2).abs_diff(b.x) <= b.r
                    && w.y > b.y
                    && (2 * b.r..=5 * b.r).contains(&(w.y - b.y))
            });
            if below {
                return Some(Finding {
                    measurement:None,
                    scene: "Город · древесина",
                    detail: "Над лесопилкой видна метка накопленной древесины. Это цель для предпросмотра, не подтверждение сбора.",
                    target: Some(Target { x: b.x, y: b.y, label: "Метка древесины" }),
                });
            }
        }
    }
    (badges.len() >= 2).then_some(Finding {
        measurement:None,
        scene: "Возможные запасы древесины",
        detail: "Видны похожие метки брёвен, но город и подпись лесопилки не подтверждены одновременно. Цель не выбрана.",
        target: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Word;
    const W: u32 = 592;
    const H: u32 = 1000;

    fn fill(rgb: &mut [u8], x: i32, y: i32, c: [u8; 3]) {
        let i = (y as usize * W as usize + x as usize) * 4;
        rgb[i..i + 3].copy_from_slice(&c);
        rgb[i + 3] = 255;
    }
    fn badge(rgb: &mut [u8], x: i32, y: i32) {
        // Original flat primitives; no game art or copied screenshots.
        for dy in -16_i32..=15 {
            for dx in -16_i32..=16 {
                if dx * dx + dy * dy >= 250 {
                    continue;
                }
                let c = if dy >= 8 {
                    [210, 208, 210]
                } else if dy <= -6 && dx < -3 {
                    [198, 197, 196]
                } else if dx < -2 && (-1..6).contains(&dy) {
                    [211, 209, 145]
                } else if dx >= 4 && dy >= 1 {
                    [90, 188, 77]
                } else {
                    [147, 103, 71]
                };
                fill(rgb, x + dx, y + dy, c);
            }
        }
    }
    fn word(s: &str, x: u32, y: u32, w: u32) -> Word {
        Word {
            text: s.to_string(),
            x,
            y,
            w,
            h: 12,
            confidence: 92.0,
        }
    }
    #[test]
    fn labeled_log_produces_a_local_preview() {
        let mut pixels = vec![0; (W * H * 4) as usize];
        badge(&mut pixels, 270, 360);
        let words = vec![
            word("Лесопилка", 240, 406, 60),
            word("Мир", 520, 920, 36),
            word("Почта", 510, 760, 50),
        ];
        let f = Frame {
            width: W,
            height: H,
            rgba: &pixels,
            words: &words,
        };
        let t = inspect(&f).unwrap().target.unwrap();
        assert!(t.x.abs_diff(270) < 8 && t.y.abs_diff(360) < 8);
    }
    #[test]
    fn multiple_badges_without_all_anchors_are_observation_only() {
        let mut pixels = vec![0; (W * H * 4) as usize];
        badge(&mut pixels, 260, 300);
        badge(&mut pixels, 400, 400);
        let words = vec![word("Лесопилка", 230, 350, 60), word("Мир", 520, 920, 36)];
        let f = Frame {
            width: W,
            height: H,
            rgba: &pixels,
            words: &words,
        };
        assert!(inspect(&f).unwrap().target.is_none());
    }
    #[test]
    fn hud_logs_alone_or_empty_input_cannot_select_input() {
        let mut pixels = vec![0; (W * H * 4) as usize];
        badge(&mut pixels, 260, 28);
        badge(&mut pixels, 450, 28);
        let words = vec![
            word("Лесопилка", 230, 80, 60),
            word("Мир", 520, 920, 36),
            word("Почта", 510, 760, 50),
        ];
        let f = Frame {
            width: W,
            height: H,
            rgba: &pixels,
            words: &words,
        };
        assert!(inspect(&f).is_none());
        assert!(inspect(&Frame {
            width: u32::MAX,
            height: 0,
            rgba: &[],
            words: &[]
        })
        .is_none());
    }
    #[test]
    fn purchase_modal_over_a_visible_town_is_not_treated_as_a_target() {
        let mut pixels = vec![0; (W * H * 4) as usize];
        badge(&mut pixels, 250, 300);
        badge(&mut pixels, 375, 365);
        let words = vec![
            word("Лесопилка", 220, 349, 60),
            word("Мир", 520, 920, 36),
            word("Почта", 510, 760, 50),
            word("Купить", 231, 560, 56),
        ];
        let f = Frame {
            width: W,
            height: H,
            rgba: &pixels,
            words: &words,
        };
        assert!(inspect(&f).is_none());
    }
    #[test]
    fn unreadable_foreign_modal_blocks_even_a_fully_visible_badge_and_hud() {
        let mut pixels = vec![0; (W * H * 4) as usize];
        // Emulator captures are opaque; transparent pixels are intentionally not read.
        for p in pixels.chunks_exact_mut(4) {
            p.copy_from_slice(&[62, 70, 55, 255]);
        }
        // Underlying game and label still visible above the overlay.
        badge(&mut pixels, 250, 280);
        let words = vec![
            word("Лесопилка", 220, 329, 60),
            word("Мир", 520, 920, 36),
            word("Почта", 510, 760, 50),
        ];
        for y in 440..610 {
            for x in 126..460 {
                fill(&mut pixels, x, y, [36, 39, 62]);
            }
        }
        // Nonuniform button text lines; OCR supplied nothing from the modal.
        for y in [461, 471, 553, 562] {
            for x in 175..365 {
                fill(&mut pixels, x, y, [232, 227, 192]);
            }
        }
        let f = Frame {
            width: W,
            height: H,
            rgba: &pixels,
            words: &words,
        };
        assert!(blocking_modal(&f));
        assert!(inspect(&f).is_none());
    }
    #[test]
    fn generic_dark_dialog_filter_does_not_reject_regular_light_task_cards() {
        let mut pixels = vec![0; (W * H * 4) as usize];
        for p in pixels.chunks_exact_mut(4) {
            p.copy_from_slice(&[60, 65, 56, 255]);
        }
        for (start, end) in [(288, 383), (420, 514), (560, 645)] {
            for y in start..end {
                for x in 126..460 {
                    fill(&mut pixels, x, y, [176, 194, 214]);
                }
            }
        }
        let f = Frame {
            width: W,
            height: H,
            rgba: &pixels,
            words: &[],
        };
        assert!(!blocking_modal(&f));
    }
    #[test]
    fn suspicious_context_or_misregistered_label_is_never_a_target() {
        let mut pixels = vec![0; (W * H * 4) as usize];
        badge(&mut pixels, 250, 300);
        badge(&mut pixels, 375, 365);
        let words = vec![
            word("Лесопилка", 75, 349, 60),
            word("Мир", 520, 920, 36),
            word("Почта", 510, 760, 50),
        ];
        let f = Frame {
            width: W,
            height: H,
            rgba: &pixels,
            words: &words,
        };
        assert!(inspect(&f).unwrap().target.is_none());
    }
}
