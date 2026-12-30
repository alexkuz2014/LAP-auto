//! Distinguish an item in the bag / listed reward from workshop production.
//! Only known English layouts, no coordinates returned, no amounts credited.
use crate::{Finding, Frame, Word};
fn in_band<'a>(f: &'a Frame<'_>, name: &str, lo: u32, hi: u32, min: f32) -> Option<&'a Word> {
    let mut it = f.words.iter().filter(|w| {
        w.confidence >= min
            && w.text.eq_ignore_ascii_case(name)
            && (lo..hi).contains(&((w.y + w.h / 2) * 1000 / f.height))
    });
    let first = it.next()?;
    it.next().is_none().then_some(first)
}
fn after(a: &Word, b: &Word, max_gap: u32) -> bool {
    a.x + a.w / 2 < b.x + b.w / 2
        && b.x.saturating_sub(a.x + a.w) <= max_gap
        && (a.y + a.h / 2).abs_diff(b.y + b.h / 2) <= a.h.max(b.h) / 2 + 1
}
fn blocked(f: &Frame<'_>) -> bool {
    !f.valid()
        || f.width < 225
        || f.height < f.width * 4 / 3
        || f.height > 3 * f.width
        || crate::resources::blocking_modal(f)
        || f.words.iter().any(|w| {
            w.confidence >= 48.
                && matches!(
                    w.text
                        .trim_matches(|c: char| !c.is_alphabetic())
                        .to_lowercase()
                        .as_str(),
                    "buy"
                        | "purchase"
                        | "checkout"
                        | "confirm"
                        | "cancel"
                        | "password"
                        | "login"
                        | "купить"
                        | "оплатить"
                        | "отмена"
                        | "подтвердить"
                )
        })
}
/// Count a fraction of pixels with the required colour inside a local region.
fn fraction(f: &Frame<'_>, cx: u32, cy: u32, r: u32, p: fn([u8; 3]) -> bool) -> u32 {
    let mut n = 0;
    let mut total = 0;
    for y in (cy.saturating_sub(r)..=(cy + r).min(f.height - 1)).step_by((r / 5).max(1) as usize) {
        for x in (cx.saturating_sub(r)..=(cx + r).min(f.width - 1)).step_by((r / 5).max(1) as usize)
        {
            n += u32::from(f.pixel(x, y).is_some_and(p));
            total += 1;
        }
    }
    n * 100 / total.max(1)
}
fn orange([r, g, b]: [u8; 3]) -> bool {
    r > 160 && r > g.saturating_add(38) && g > b.saturating_add(35)
}
fn purple([r, g, b]: [u8; 3]) -> bool {
    r > 85 && b > 110 && r > g.saturating_add(28) && b > g.saturating_add(55)
}
fn blue([r, g, b]: [u8; 3]) -> bool {
    b > 105 && b > r.saturating_add(45) && g > r.saturating_add(25)
}
fn green([r, g, b]: [u8; 3]) -> bool {
    g > 93 && g > r.saturating_add(22) && g > b.saturating_add(25)
}
fn neutral([r, g, b]: [u8; 3]) -> bool {
    (55..190).contains(&r) && r.abs_diff(g) < 22 && b >= r && b.abs_diff(g) < 27
}
fn tan([r, g, b]: [u8; 3]) -> bool {
    r > 165 && g > 123 && r > g.saturating_add(5) && g > b.saturating_add(20)
}
fn cyan([r, g, b]: [u8; 3]) -> bool {
    b > 145 && g > 115 && b > r.saturating_add(58) && g > r.saturating_add(40)
}
/// Material strip in the EN Fuse page, not crafting, spending or a city claim.
pub fn cloth(f: &Frame<'_>) -> Option<Finding> {
    if blocked(f) {
        return None;
    }
    let gear = in_band(f, "Gear", 0, 135, 68.)?;
    let workshop = in_band(f, "Workshop", 0, 135, 68.)?;
    let craft = in_band(f, "Craft", 45, 210, 65.)?;
    let dismantle = in_band(f, "Dismantle", 45, 210, 65.)?;
    let fuse = in_band(f, "Fuse", 45, 210, 68.)?;
    let salvage = in_band(f, "Salvage", 45, 210, 65.)?;
    let select = in_band(f, "Select", 115, 285, 73.)?;
    let materials = in_band(f, "Materials", 115, 285, 73.)?;
    let group = in_band(f, "Gear", 490, 720, 70.)?;
    let material = in_band(f, "Material", 490, 720, 45.)?;
    if !after(gear, workshop, f.width / 15)
        || !after(craft, dismantle, f.width / 3)
        || !after(dismantle, fuse, f.width / 3)
        || !after(fuse, salvage, f.width / 3)
        || !after(select, materials, f.width / 15)
        || !after(group, material, f.width / 15)
    {
        return None;
    }
    if gear.y >= craft.y || fuse.y >= select.y || select.y >= group.y {
        return None;
    }
    // The selected Fuse tab is pale; the adjacent Dismantle tab is dark.
    // The four headings also appear on every other tab.
    let tab_sample = |w: &Word| f.pixel(w.x.saturating_sub((f.width / 65).max(2)), w.y + w.h / 2);
    if !matches!(tab_sample(fuse),Some([r,g,b]) if r>=170&&g>=170&&b>=170&&r.abs_diff(b)<45)
        || !matches!(tab_sample(dismantle),Some([r,g,b]) if r<115&&g<125&&b<140)
    {
        return None;
    }
    let center = (group.x + material.x + material.w) / 2;
    if center.abs_diff(f.width / 2) > f.width / 12 {
        return None;
    }
    // Probe a row beneath its semantic heading. Demand the ordered rarity
    // colours on *five* equally spaced tiles plus fabric inside the last tile.
    let top = group.y + group.h;
    let r = (f.width / 60).max(2);
    let aligned = (16..=20).any(|spacing| {
        let step = f.width * spacing / 100;
        let offset = f.width * 52 / 1000;
        if center < 2 * step + offset || center + 2 * step + r >= f.width {
            return false;
        }
        (7..=14).any(|dy| {
            let y = top + f.width * dy / 100;
            let bins: [fn([u8; 3]) -> bool; 5] = [orange, purple, blue, green, neutral];
            bins.iter().enumerate().all(|(i, c)| {
                fraction(f, center - 2 * step + i as u32 * step - offset, y, r, *c) >= 35
            }) && fraction(f, center + 2 * step, y + f.width / 40, r * 2, tan) >= 18
        })
    });
    aligned.then_some(Finding {measurement:None,scene:"Мастерская снаряжения · ткань",detail:"Ткань видна среди материалов во вкладке Fuse. Это уже имеющийся материал, не готовая продукция ткацкой мастерской. Синтез не выполнялся.",target:None})
}
/// Resource-specific subview of a receipt. A stone on another panel, a
/// plunder report entry or a generic chest does not satisfy this rule.
pub fn gearstone(f: &Frame<'_>) -> Option<Finding> {
    if blocked(f) || crate::world::inspect(f)?.scene != "Награды тайной операции"
    {
        return None;
    }
    let stone = in_band(f, "Gearstone", 190, 540, 82.)?;
    let potion = in_band(f, "Antitoxin", 190, 540, 80.)?;
    if !after(potion, stone, f.width / 6) {
        return None;
    }
    let x = stone.x + stone.w / 2;
    let d = f.width / 10;
    let y = stone.y.checked_sub(d)?;
    let r = (stone.w / 8).max(2);
    if fraction(f, x, y, r * 2, cyan) < 18 {
        return None;
    }
    if [x.saturating_sub(stone.w * 2 / 5), x + stone.w * 2 / 5]
        .into_iter()
        .all(|sx| fraction(f, sx, y, r, green) < 16)
    {
        return None;
    }
    Some(Finding {
        measurement: None,
        scene: "Тайная операция · камни снаряжения",
        detail: "Камни снаряжения указаны в верхнем ряду выдачи наград. Это не готовая плавильня и не подтверждение изменения баланса.",
        target: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn word(text: &str, x: u32, y: u32, w: u32, h: u32) -> Word {
        Word {
            x,
            y,
            w,
            h,
            text: text.into(),
            confidence: 92.,
        }
    }
    fn rect(p: &mut [u8], w: u32, x: u32, y: u32, dx: u32, dy: u32, c: [u8; 3]) {
        for yy in y..y + dy {
            for xx in x..x + dx {
                let k = ((yy * w + xx) * 4) as usize;
                p[k..k + 3].copy_from_slice(&c);
            }
        }
    }
    fn frame<'a>(w: u32, h: u32, p: &'a [u8], words: &'a [Word]) -> Frame<'a> {
        Frame {
            width: w,
            height: h,
            rgba: p,
            words,
        }
    }
    #[test]
    fn five_tiles_and_selected_fuse_context_never_return_input() {
        let (w, h) = (320, 680);
        let mut p = vec![230; w as usize * h as usize * 4];
        p.chunks_exact_mut(4).for_each(|c| c[3] = 255);
        let mut words = vec![
            word("Gear", 70, 12, 30, 12),
            word("Workshop", 107, 12, 75, 12),
            word("Craft", 37, 67, 27, 12),
            word("Dismantle", 99, 67, 58, 12),
            word("Fuse", 188, 67, 28, 12),
            word("Salvage", 250, 67, 50, 12),
            word("Select", 95, 108, 52, 13),
            word("Materials", 155, 108, 68, 13),
            word("Gear", 126, 400, 30, 10),
            word("Material", 161, 400, 40, 10),
        ];
        rect(&mut p, w, 93, 65, 6, 16, [42, 52, 66]);
        let colors = [
            [201, 110, 18],
            [130, 36, 150],
            [58, 133, 194],
            [66, 133, 65],
            [86, 100, 110],
        ];
        for (i, c) in colors.iter().enumerate() {
            rect(&mut p, w, 23 + 58 * i as u32, 426, 49, 47, *c);
        }
        rect(&mut p, w, 267, 435, 25, 24, [230, 200, 147]);
        let run = |p: &[u8], words: &[Word]| cloth(&frame(w, h, p, words));
        assert_eq!(run(&p, &words).unwrap().target, None);
        let mut overlay = p.clone();
        rect(&mut overlay, w, 40, 160, 230, 200, [36, 37, 43]);
        assert_eq!(run(&overlay, &words), None, "unknown central plate");
        words.push(word("Buy", 125, 200, 30, 15));
        assert_eq!(run(&p, &words), None);
        words.pop();
        let mut four = p.clone();
        rect(&mut four, w, 251, 421, 65, 57, [230; 3]);
        assert_eq!(run(&four, &words), None);
        words[6].text = "Highest".into();
        assert_eq!(run(&p, &words), None);
    }
    #[test]
    fn gearstone_is_listed_loot_not_smelter_or_generic_currency() {
        let (w, h) = (548, 971);
        let mut p = vec![225; w as usize * h as usize * 4];
        p.chunks_exact_mut(4).for_each(|c| c[3] = 255);
        let mut words = vec![
            word("Covert", 161, 552, 60, 13),
            word("Operation", 229, 552, 92, 17),
            word("Report", 330, 552, 61, 17),
            word("Antitoxin", 130, 328, 78, 13),
            word("Gearstone", 239, 329, 77, 12),
        ];
        rect(&mut p, w, 235, 246, 84, 66, [65, 149, 58]);
        rect(&mut p, w, 258, 259, 34, 32, [42, 190, 241]);
        let run = |p: &[u8], words: &[Word]| gearstone(&frame(w, h, p, words));
        assert_eq!(run(&p, &words).unwrap().target, None);
        let mut no_icon = p.clone();
        rect(&mut no_icon, w, 235, 246, 84, 66, [202, 202, 201]);
        assert_eq!(run(&no_icon, &words), None);
        words.push(word("Gearstone", 14, 340, 65, 10));
        assert_eq!(run(&p, &words), None);
        words.pop();
        words[0].text = "Shop".into();
        assert_eq!(run(&p, &words), None);
    }
}
