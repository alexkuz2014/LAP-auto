//! Evidence-backed observations of selected early-game screens, not a tutorial player.
//! No coordinates, arbitrary OCR output or inferred reward/completion.
use crate::{Finding, Frame, Word};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stage {
    Prologue,
    MedicineObjective,
    MedicineWait,
    CeliaTreatment,
    TavernReward,
    ClinicStarsReward,
}
impl Stage {
    const ALL: [Self; 6] = [
        Self::Prologue,
        Self::MedicineObjective,
        Self::MedicineWait,
        Self::CeliaTreatment,
        Self::TavernReward,
        Self::ClinicStarsReward,
    ];
    pub fn label_ru(self) -> &'static str {
        match self {
            Self::Prologue => "Обучение · вступительный диалог",
            Self::MedicineObjective => "Обучение · забрать лекарство",
            Self::MedicineWait => "Обучение · ожидание лекарства",
            Self::CeliaTreatment => "Обучение · процедуры Селии",
            Self::TavernReward => "Обучение · таверна построена",
            Self::ClinicStarsReward => "Клиника · доступна награда за 17 звёзд",
        }
    }
    pub fn guidance_ru(self) -> &'static str {
        match self {
        Self::Prologue=>"Чумной доктор задаёт вопрос о городе. Прочитайте реплику и продолжите диалог в игре. Следующий шаг пока не виден.",
        Self::MedicineObjective=>"Цель клиники: забрать три лекарства. Счётчик 0/3; найдите стойку с лекарствами. Запас на полке из этого кадра не следует.",
        Self::MedicineWait=>"На карточке 0/3. У полок видны три знака недоступности. Дождитесь смены состояния.",
        Self::CeliaTreatment=>"Идёт отсчёт лечения Селии: на экране 0 из 5 процедур. Проверьте необходимый предмет в игре; выздоровление не подтверждено.",
        Self::TavernReward=>"На экране задания указано 1/1 и доступна награда. Её получение и окончание обучения не подтверждены.",
        Self::ClinicStarsReward=>"На шкале клиники показано 17 звёзд и доступна кнопка «Забрать». Это предложение награды, а не подтверждение получения или окончания обучения.",
    }
    }
    fn finding(self) -> Finding {
        Finding {
            scene: self.label_ru(),
            detail: self.guidance_ru(),
            target: None,
            measurement: None,
        }
    }
}
pub fn tutorial_guidance(scene: &str) -> Option<&'static str> {
    Stage::ALL
        .into_iter()
        .find(|s| s.label_ru() == scene)
        .map(Stage::guidance_ru)
}
pub fn stage_of(f: &Finding) -> Option<Stage> {
    Stage::ALL.into_iter().find(|s| {
        f.scene == s.label_ru()
            && f.detail == s.guidance_ru()
            && f.target.is_none()
            && f.measurement.is_none()
    })
}

type Box4 = (u32, u32, u32, u32);
fn norm(s: &str) -> String {
    s.trim_matches(|c: char| !c.is_alphanumeric() && c != '/')
        .to_lowercase()
}
fn has(f: &Frame<'_>, zone: Box4, word: &str) -> bool {
    f.words.iter().any(|w| {
        let x = (w.x + w.w / 2) * 1000 / f.width;
        let y = (w.y + w.h / 2) * 1000 / f.height;
        (zone.0..=zone.2).contains(&x)
            && (zone.1..=zone.3).contains(&y)
            && w.confidence >= 69.0
            && norm(&w.text) == word
    })
}
fn rgb(f: &Frame<'_>, x: u32, y: u32) -> [u8; 3] {
    f.pixel(x * f.width / 1000, y * f.height / 1000)
        .unwrap_or([0; 3])
}
fn light([r, g, b]: [u8; 3]) -> bool {
    r > 192 && g > 199 && b > 206 && r.abs_diff(b) < 45
}
fn dark([r, g, b]: [u8; 3]) -> bool {
    (38..113).contains(&r) && (40..115).contains(&g) && (44..124).contains(&b) && b.abs_diff(r) < 35
}
fn blue([r, g, b]: [u8; 3]) -> bool {
    b > 140 && b.saturating_sub(r) > 70 && b.saturating_sub(g) > 35
}
fn green([r, g, b]: [u8; 3]) -> bool {
    g > 118 && g.saturating_sub(r) > 27 && g.saturating_sub(b) > 65
}
fn sand([r, g, b]: [u8; 3]) -> bool {
    r > 216 && g > 171 && r > g && r.saturating_sub(b) > 49
}
fn paper([r, g, b]: [u8; 3]) -> bool {
    r > 181 && g > 150 && b > 120 && r > g && g > b
}
fn portrait(f: &Frame<'_>) -> bool {
    f.width >= 200
        && f.height >= 360
        && f.width * 100 >= f.height * 40
        && f.width * 100 <= f.height * 68
}
fn med_card(f: &Frame<'_>) -> bool {
    [(330, 150), (470, 135), (660, 158), (430, 170)]
        .into_iter()
        .all(|(x, y)| light(rgb(f, x, y)))
        && dark(rgb(f, 650, 173))
}
fn dialog_card(f: &Frame<'_>) -> bool {
    [(45, 870), (890, 880), (850, 935), (400, 923)]
        .into_iter()
        .all(|(x, y)| light(rgb(f, x, y)))
}
fn red_marker(f: &Frame<'_>, cx: u32, cy: u32) -> bool {
    let mut red = 0;
    for dx in [-26i32, -13, 0, 13, 26] {
        for dy in [-13i32, -6, 0, 6, 13] {
            let [r, g, b] = rgb(f, (cx as i32 + dx) as u32, (cy as i32 + dy) as u32);
            if r > 115 && r.saturating_sub(g) > 68 && r.saturating_sub(b) > 72 && g.abs_diff(b) < 40
            {
                red += 1;
            }
        }
    }
    red >= 4
}
fn shelves_blocked(f: &Frame<'_>) -> bool {
    [(805, 135), (835, 219), (830, 316)]
        .into_iter()
        .all(|(x, y)| red_marker(f, x, y))
        && paper(rgb(f, 445, 190))
        && paper(rgb(f, 710, 193))
}
fn clock(s: &str) -> bool {
    let n = s.as_bytes();
    n.len() == 8
        && n[2] == b':'
        && n[5] == b':'
        && n.iter()
            .enumerate()
            .all(|(i, b)| i == 2 || i == 5 || b.is_ascii_digit())
        && &n[..2] <= b"24".as_slice()
        && n[3] < b'6'
        && n[6] < b'6'
        && s != "00:00:00"
}
fn has_clock(f: &Frame<'_>) -> bool {
    f.words.iter().any(|w| {
        w.confidence >= 75.
            && clock(&w.text)
            && (280..=710).contains(&((w.x + w.w / 2) * 1000 / f.width))
            && (30..=110).contains(&((w.y + w.h / 2) * 1000 / f.height))
    })
}
// Find the middle of the primary green button *inside the gold quest row*.
// Used only for reading its label when small; never exported as an input target.
fn quest_button_box(f: &Frame<'_>) -> Option<Box4> {
    let (mut left, mut right, mut top, mut bottom) = (1000u32, 0u32, 1000u32, 0u32);
    for y in (209..345).step_by(5) {
        if !(sand(rgb(f, 420, y)) && sand(rgb(f, 500, y))) {
            continue;
        }
        for x in (635..957).step_by(5) {
            if green(rgb(f, x, y)) {
                left = left.min(x);
                right = right.max(x);
                top = top.min(y);
                bottom = bottom.max(y);
            }
        }
    }
    if right <= left || bottom <= top {
        return None;
    }
    if right - left < 135 || right - left > 294 || bottom - top < 22 || bottom - top > 64 {
        return None;
    }
    let (xc, yc) = ((left + right) / 2, (top + bottom) / 2);
    Some((xc - 103, yc - 29, xc + 103, yc + 27))
}
fn tavern_reward(f: &Frame<'_>) -> bool {
    // Permit the documented title/claim card with and without the host window border.
    let header = (80, 12, 580, 105);
    let main = (260, 110, 740, 211);
    let task = (13, 160, 590, 281);
    let claim = (635, 212, 965, 350);
    let side = (235, 308, 750, 450);
    ["main", "quest"]
        .into_iter()
        .all(|s| has(f, header, s) && has(f, main, s))
        && ["construct", "tavern", "1/1"]
            .into_iter()
            .all(|s| has(f, task, s))
        && has(f, claim, "claim")
        && has(f, side, "side")
        && has(f, side, "quest")
        && f.words.iter().any(|w| {
            norm(&w.text) == "claim" && w.confidence >= 69. && {
                let (x, y) = (
                    (w.x + w.w / 2) * 1000 / f.width,
                    (w.y + w.h / 2) * 1000 / f.height,
                );
                (635..=965).contains(&x)
                    && (212..=350).contains(&y)
                    && x > 80
                    && x < 930
                    && green(rgb(f, x - 75, y))
                    && green(rgb(f, x + 65, y))
                    && (sand(rgb(f, 420, y)) && sand(rgb(f, 500, y)))
            }
        })
}
// Only the documented RU clinic track: gold central star, filled first two
// rail segments, unfilled two segments on the right, and green footer action.
// This read-only layout gate never reveals a click point or acts on a reward.
fn clinic_track(f: &Frame<'_>) -> bool {
    let gold = |[r, g, b]: [u8; 3]| r > 165 && g > 110 && r > g && g.saturating_sub(b) > 65;
    let slate = |[r, g, b]: [u8; 3]| r < 116 && g > r && b > g && b < 146;
    [(510,635),(475,652),(200,849),(420,849)].into_iter().all(|(x,y)| gold(rgb(f,x,y)))
        && [(630,570),(850,570),(585,850),(810,850)].into_iter().all(|(x,y)| slate(rgb(f,x,y)))
        && [(355,946),(609,953)].into_iter().all(|(x,y)| green(rgb(f,x,y)))
}
pub(crate) fn blocking_overlay(f: &Frame<'_>) -> bool {
    f.words.iter().any(|w| {
        w.confidence >= 65.0
            && matches!(
                norm(&w.text).as_str(),
                "1051" | "purchase" | "checkout" | "покупка" | "получено" | "notice"
            )
    })
}
pub(crate) fn inspect(f: &Frame<'_>) -> Option<Finding> {
    if !portrait(f) || blocking_overlay(f) {
        return None;
    }
    let mut hits = Vec::with_capacity(2);
    // Grey speech panel alone, a "continue" overlay or speaker alone are insufficient.
    let line = (40, 854, 825, 931);
    let more = (125, 925, 940, 978);
    if dialog_card(f)
        && ["что", "случилось", "этом", "городе"]
            .into_iter()
            .all(|w| has(f, line, w))
        && has(f, more, "нажмите")
        && has(f, more, "чтобы")
    {
        hits.push(Stage::Prologue)
    }
    if med_card(f)
        && has(f, (439, 121, 679, 149), "забрать")
        && has(f, (429, 146, 682, 166), "лекарство")
        && has(f, (445, 159, 665, 185), "0/3")
    {
        hits.push(if shelves_blocked(f) {
            Stage::MedicineWait
        } else {
            Stage::MedicineObjective
        });
    }
    let goal = (80, 677, 930, 785);
    if has_clock(f)
        && ["селию", "селию.до"]
            .iter()
            .any(|name| has(f, (150, 84, 903, 142), name))
        && has(f, (150, 84, 903, 142), "конца")
        && has(f, (150, 84, 903, 142), "отсчета")
        && [
            "требуется",
            "пройти",
            "0/5",
            "процедур",
            "восстановления",
            "рассудка",
        ]
        .into_iter()
        .all(|word| has(f, goal, word))
        && blue(rgb(f, 340, 912))
        && blue(rgb(f, 610, 905))
    {
        hits.push(Stage::CeliaTreatment)
    }
    if clinic_track(f)
        && ["звезды", "звёзды"].iter().any(|w| has(f,(14,546,246,591),w))
        && has(f,(449,689,554,729),"17")
        && has(f,(329,929,669,977),"забрать")
    {
        hits.push(Stage::ClinicStarsReward);
    }
    if tavern_reward(f) {
        hits.push(Stage::TavernReward)
    }
    (hits.len() == 1).then(|| hits[0].finding())
}

// At most two tiny local OCR crops once per *whole* analysis when a
// distinctive HUD template exists. Only the closed tokens below survive.
// The ratio uses high-contrast inversion; never accept arbitrary digits.
pub(crate) fn supplement(
    f: &Frame<'_>,
    p: &lap_screen_text::TesseractProvider,
    active: impl Fn() -> bool,
) -> Vec<Word> {
    if !active() || !portrait(f) {
        return vec![];
    }
    let mut out = vec![];
    if clinic_track(f) {
        crop(f,p,(333,929,669,975),false,&["забрать"],&mut out);
        if !active() { return vec![]; }
        // Only the large current balance, never a number from the reward row.
        crop(f,p,(440,687,563,727),false,&["17"],&mut out);
        return out;
    }
    if med_card(f) {
        crop(
            f,
            p,
            (435, 125, 675, 164),
            false,
            &["забрать", "лекарство"],
            &mut out,
        );
        if !active() {
            return vec![];
        }
        // In reduced renders the pale frame above the counter occupies an
        // entire pixel. Isolate the same ratio, without interpreting a dim 3 as 0/3.
        let ratio = if f.width <= 460 {
            (525, 165, 594, 177)
        } else {
            (513, 164, 609, 177)
        };
        crop(f, p, ratio, true, &["0/3"], &mut out);
    } else if dialog_card(f) {
        crop(
            f,
            p,
            (200, 925, 951, 960),
            false,
            &["нажмите", "чтобы", "продолжить"],
            &mut out,
        );
    }
    if out.is_empty() && active() && f.width <= 460 {
        if let Some(zone) = quest_button_box(f) {
            crop(f, p, zone, false, &["claim"], &mut out);
        }
    }
    out
}
fn crop(
    f: &Frame<'_>,
    p: &lap_screen_text::TesseractProvider,
    zone: Box4,
    invert: bool,
    allowed: &[&str],
    out: &mut Vec<Word>,
) {
    let (x, y) = (f.width * zone.0 / 1000, f.height * zone.1 / 1000);
    let (cw, ch) = (f.width * zone.2 / 1000 - x, f.height * zone.3 / 1000 - y);
    if cw < 5 || ch < 4 || cw * ch > 160_000 {
        return;
    }
    let ow = (cw * 4).min(1400);
    let oh = ch * ow / cw;
    if oh < 4 || ow * oh > 600_000 {
        return;
    }
    let mut roi = image::RgbaImage::new(cw, ch);
    for (dx, dy, pixel) in roi.enumerate_pixels_mut() {
        let Some([r, g, b]) = f.pixel(x + dx, y + dy) else {
            return;
        };
        *pixel = image::Rgba(if invert {
            let v = 255 - g;
            [v, v, v, 255]
        } else {
            [r, g, b, 255]
        });
    }
    let up = image::imageops::resize(&roi, ow, oh, image::imageops::FilterType::Lanczos3);
    let Ok(src) =
        lap_screen_text::Frame::new(1, ow, oh, lap_screen_text::PixelFormat::Rgba8, up.as_raw())
    else {
        return;
    };
    let Ok(obs) = lap_screen_text::recognize(
        &src,
        lap_screen_text::Rect {
            x: 0,
            y: 0,
            width: ow,
            height: oh,
        },
        Some(p),
        lap_screen_text::Approval::ReadOneCrop,
    ) else {
        return;
    };
    for w in obs.lines.into_iter().flat_map(|l| l.words) {
        let canon = norm(&w.text);
        if w.confidence < 69.0 || !allowed.contains(&canon.as_str()) {
            continue;
        }
        let a = w.bounds;
        let left = a.x * cw / ow;
        let top = a.y * ch / oh;
        out.push(Word {
            text: canon,
            x: x + left,
            y: y + top,
            w: ((a.x + a.width) * cw).div_ceil(ow) - left,
            h: ((a.y + a.height) * ch).div_ceil(oh) - top,
            confidence: w.confidence,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const W: u32 = 500;
    const H: u32 = 1000;
    fn bg() -> Vec<u8> {
        [9, 15, 20, 255].repeat((W * H) as usize)
    }
    fn px(pix: &mut [u8], x: u32, y: u32, c: [u8; 3]) {
        let i = ((y * H / 1000 * W + x * W / 1000) * 4) as usize;
        pix[i..i + 3].copy_from_slice(&c)
    }
    fn word(s: &str, x: u32, y: u32) -> Word {
        Word {
            text: s.into(),
            x: x * W / 1000 - 1,
            y: y * H / 1000 - 1,
            w: 2,
            h: 2,
            confidence: 95.,
        }
    }
    fn see(p: &[u8], w: &[Word]) -> Option<Stage> {
        let f = Frame {
            width: W,
            height: H,
            rgba: p,
            words: w,
        };
        crate::inspect_focused(&f, crate::Focus::Tutorial)
            .as_ref()
            .and_then(stage_of)
    }
    #[test]
    fn medicine_card_requires_explicit_words_counter_and_pixels() {
        let mut p = bg();
        let mut w = vec![
            word("Забрать", 550, 137),
            word("лекарство", 550, 153),
            word("0/3", 560, 171),
        ];
        assert_eq!(see(&p, &w), None);
        for (x, y) in [(330, 150), (470, 135), (660, 158), (430, 170)] {
            px(&mut p, x, y, [211, 219, 228]);
        }
        px(&mut p, 650, 173, [74, 80, 87]);
        assert_eq!(see(&p, &w), Some(Stage::MedicineObjective));
        for v in ["1/3", "3/3", "0/0", "0/30", "3"] {
            w[2].text = v.into();
            assert_eq!(see(&p, &w), None);
        }
        w[2].text = "0/3".into();
        w[2].confidence = 40.;
        assert_eq!(see(&p, &w), None);
        w[2].confidence = 98.;
        w[1].y = 700;
        assert_eq!(see(&p, &w), None);
        w[1].y = 152;
        w.push(word("[1051]", 500, 410));
        assert_eq!(see(&p, &w), None);
    }
    #[test]
    fn anonymous_continue_or_receipt_is_not_prologue() {
        let mut p = bg();
        for (x, y) in [(45, 870), (890, 880), (850, 935), (400, 923)] {
            px(&mut p, x, y, [215, 220, 229]);
        }
        let mut ws = vec![word("Нажмите,", 430, 943), word("чтобы", 550, 943)];
        assert_eq!(see(&p, &ws), None);
        for (x, s) in [
            (100, "Что"),
            (230, "случилось"),
            (420, "этом"),
            (590, "городе?!"),
        ] {
            ws.push(word(s, x, 890));
        }
        assert_eq!(see(&p, &ws), Some(Stage::Prologue));
        ws.push(word("Получено", 500, 215));
        assert_eq!(see(&p, &ws), None);
    }
    #[test]
    fn fixed_labels_and_no_executable_targets() {
        for stage in Stage::ALL {
            let finding = stage.finding();
            assert_eq!(stage_of(&finding), Some(stage));
            assert_eq!(tutorial_guidance(finding.scene), Some(stage.guidance_ru()));
            assert_eq!(
                stage_of(&Finding {
                    detail: "arbitrary",
                    ..finding
                }),
                None
            );
            assert_eq!((finding.measurement, finding.target), (None, None));
        }
        assert_eq!(tutorial_guidance("Обучение · произвольная строка"), None);
    }
    #[test]
    fn clinic_track_requires_title_current_value_footer_and_consistent_evidence() {
        let mut p = bg();
        let mut ws = vec![word("Звезды",130,571),word("17",499,708),word("Забрать",500,953)];
        assert_eq!(see(&p,&ws),None);
        for (x,y) in [(510,635),(475,652),(200,849),(420,849)] { px(&mut p,x,y,[239,180,60]); }
        for (x,y) in [(630,570),(850,570),(585,850),(810,850)] { px(&mut p,x,y,[57,71,91]); }
        for (x,y) in [(355,946),(609,953)] { px(&mut p,x,y,[117,181,54]); }
        let stage = Some(Stage::ClinicStarsReward);
        assert_eq!(see(&p,&ws),stage);
        for i in 0..3 {
            let removed=ws.remove(i); assert_eq!(see(&p,&ws),None); ws.insert(i,removed);
        }
        let original=ws[1].clone();
        ws[1]=word("17",499,881); assert_eq!(see(&p,&ws),None); // same number on the reward row only
        ws[1]=word("18",499,708); assert_eq!(see(&p,&ws),None);
        ws[1]=original; ws.push(word("Получено",500,415)); assert_eq!(see(&p,&ws),None);
        ws.pop(); px(&mut p,585,850,[239,180,60]); assert_eq!(see(&p,&ws),None);
    }
    #[test]
    fn time_alone_or_past_zero_is_not_a_procedure() {
        assert!(!clock("00:00:00"));
        assert!(!clock("23:88:11"));
        assert!(!clock("01:02:ff"));
        assert!(clock("23:58:45"));
        assert_eq!(
            see(&bg(), &[word("23:58:45", 500, 73), word("(0/5)", 600, 703)]),
            None
        );
    }
}
