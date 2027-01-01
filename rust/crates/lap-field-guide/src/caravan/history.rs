//! Read-only recognition of the English carousel of past attacks. A row is
//! historical evidence, not proof of an active attempt, current squad state,
//! or actual credited loot. Never export player names or timestamps.
use crate::{Finding, Frame, Word};

fn x(f: &Frame<'_>, w: &Word) -> u32 { (w.x + w.w / 2) * 1000 / f.width }
fn y(f: &Frame<'_>, w: &Word) -> u32 { (w.y + w.h / 2) * 1000 / f.height }
fn is(w: &Word, s: &str) -> bool {
    w.confidence >= 80.0 && w.text.trim_matches(|c: char| !c.is_alphanumeric()).eq_ignore_ascii_case(s)
}
fn in_box(f: &Frame<'_>, s: &str, x0: u32, x1: u32, y0: u32, y1: u32) -> bool {
    f.words.iter().any(|w| is(w, s) && (x0..=x1).contains(&x(f, w)) && (y0..=y1).contains(&y(f, w)))
}
fn same_line<'a>(f: &'a Frame<'a>, cy: u32) -> Vec<&'a Word> {
    let mut list = f.words.iter().filter(|w| w.confidence >= 80.0 && y(f, w).abs_diff(cy) <= 8).collect::<Vec<_>>();
    list.sort_unstable_by_key(|w| w.x);
    list
}
fn ordered(words: &[&Word], labels: &[&str]) -> bool {
    let mut remaining = labels.iter();
    let mut next = remaining.next();
    for w in words {
        if next.is_some_and(|s| is(w, s)) { next = remaining.next(); }
    }
    next.is_none()
}
fn date(s: &str) -> bool {
    let p = s.split('-').collect::<Vec<_>>();
    p.len() == 3 && p[0].len() == 4 && p[1].len() == 2 && p[2].len() == 2
        && p.iter().all(|s| s.bytes().all(|b| b.is_ascii_digit()))
        && p[0].parse::<u16>().is_ok_and(|v| (2020..=2099).contains(&v))
        && p[1].parse::<u8>().is_ok_and(|v| (1..=12).contains(&v))
        && p[2].parse::<u8>().is_ok_and(|v| (1..=31).contains(&v))
}
fn time(s: &str) -> bool {
    let p = s.split(':').collect::<Vec<_>>();
    p.len() == 3 && p.iter().all(|s| s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit()))
        && p[0].parse::<u8>().is_ok_and(|v| v < 24)
        && p[1..].iter().all(|s| s.parse::<u8>().is_ok_and(|v| v < 60))
}

/// The two independently dated card rows and distinctive top tabs came from
/// a public player's full-width gameplay-pane crop. Defense Failed, a manifest,
/// a generic victory banner or a warning about reclaimed cargo cannot count.
pub(super) fn inspect(f: &Frame<'_>) -> Option<Finding> {
    if !(450..=740).contains(&(f.width * 1000 / f.height)) || super::occluded(f) { return None; }
    if !in_box(f, "Plunder", 35, 205, 0, 140)
        || !in_box(f, "My", 275, 425, 0, 125)
        || !in_box(f, "Caravan", 240, 475, 0, 155)
        || !in_box(f, "Favorite", 510, 745, 0, 140)
        || !in_box(f, "Alliance", 750, 990, 0, 135)
        || !in_box(f, "Stable", 770, 990, 0, 155) { return None; }
    let tab = f.words.iter().find(|w| is(w, "Plunder") && x(f, w) <= 205 && y(f, w) <= 140)?;
    let bottom = ((tab.y + tab.h) * 1000 / f.height).saturating_add(5);
    let sample = |cx, cy| f.pixel(f.width * cx / 1000, f.height * cy / 1000);
    let selected = sample(70, bottom)?;
    let other = sample(510, bottom)?;
    if selected.iter().any(|&v| v < 148) || other.iter().any(|&v| v > 150) { return None; }
    let mut matched = Vec::new();
    for header in f.words.iter().filter(|w| is(w, "Attack") && (200..=385).contains(&x(f, w)) && y(f, w) >= bottom) {
        let cy = y(f, header);
        let heading = same_line(f, cy);
        let required = if ordered(&heading, &["Attack", "Victory"]) { &["You", "plundered", "caravan"][..] }
            else if ordered(&heading, &["Attack", "Defeat"]) { &["You", "failed", "to", "attack", "caravan"][..] }
            else { continue };
        let Some(body) = f.words.iter().find(|w| is(w, "You") && (200..=350).contains(&x(f, w))
            && (17..=45).contains(&y(f, w).saturating_sub(cy)) && ordered(&same_line(f, y(f, w)), required)) else { continue; };
        let Some(stamp) = f.words.iter().find(|w| w.confidence >= 80.0 && x(f, w) >= 625 && date(&w.text)
            && (20..=60).contains(&y(f, w).saturating_sub(y(f, body)))
            && same_line(f, y(f, w)).iter().any(|clock| clock.x > w.x + w.w && time(&clock.text))) else { continue; };
        let Some(rgb) = sample(210, y(f, stamp)) else { continue; };
        if rgb.iter().any(|&v| v < 165) || rgb.iter().max()? - rgb.iter().min()? > 60 { continue; }
        if matched.iter().any(|&other: &u32| other.abs_diff(cy) < 70) { continue; }
        matched.push(cy);
    }
    (matched.len() >= 2).then_some(Finding{
        measurement: None, scene: "Караваны: история атак",
        detail: "Видны датированные записи о прошлых атаках. Они не подтверждают текущую попытку, состав добычи или состояние отряда. Ничего не нажато.",
        target: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn archive_rows_require_valid_timestamps() {
        assert!(date("2026-08-02") && time("16:27:19"));
        for bad in ["2026-99-02", "26-08-02", "2026-01-00", "2026/08/02"] { assert!(!date(bad)); }
        for bad in ["24:00:00", "15:60:00", "01:42", "1:42:08", "15:00:67"] { assert!(!time(bad)); }
    }
    #[test]
    fn history_never_reports_current_attempt_and_rejects_mixed_rows() {
        let (width, height) = (680, 1080);
        let mut pixels = vec![220; (width * height * 4) as usize];
        for p in pixels.chunks_exact_mut(4) { p[3] = 255; }
        // Static synthetic geometry, not an actual screen or game assets.
        for py in 0..90 { for px in 200..width { let i = (4 * (py * width + px)) as usize; pixels[i..i+3].fill(90); } }
        let make = |text: &str, x, y, w, h| Word { text: text.into(), x, y, w, h, confidence: 96.0 };
        let mut words = vec![make("Plunder",36,20,108,37), make("My",240,15,35,25),
            make("Caravan",204,43,104,20), make("Favorite",374,28,101,21),
            make("Alliance",540,14,103,21), make("Stable",553,41,78,22)];
        words.extend([make("Attack",157,94,80,22), make("Victory",245,94,88,27),
            make("You",156,131,38,17), make("plundered",202,130,104,22),
            make("caravan.",444,134,89,14),make("2026-08-02",452,176,107,14),make("16:27:19",569,176,81,14)]);
        words.extend([make("Attack",156,690,81,22), make("Defeat",246,690,83,22),
            make("You",156,727,38,16),make("failed",201,725,57,19),make("to",265,728,19,16),
            make("attack",291,726,62,18),make("caravan.",518,730,89,14),
            make("2026-08-02",451,771,108,15),make("16:21:54",569,772,81,14)]);
        let detect = |words:&[Word]| super::super::inspect(&Frame { width, height, rgba:&pixels, words });
        let got = detect(&words).unwrap();
        assert_eq!(got.scene,"Караваны: история атак"); assert_eq!(got.target,None); assert_eq!(got.measurement,None);
        words[13].text="Defense".into();words[14].text="Failed".into();assert!(detect(&words).is_none());
        words[13].text="Attack".into();words[14].text="Defeat".into();words.last_mut().unwrap().text="99:99:99".into();
        assert!(detect(&words).is_none());
        words.last_mut().unwrap().text="16:21:54".into();words.push(make("Buy",300,900,60,20));
        assert!(detect(&words).is_none());
    }
    #[test]
    #[ignore = "external public video crops; no game assets are bundled"]
    fn replay_public_archive_and_controls() {
        use crate::reader;
        let p = reader::default_provider(reader::Language::English).unwrap();
        let dir = std::path::PathBuf::from(std::env::var_os("LAP_CARAVAN_VIDEO_FRAMES").unwrap());
        let history = reader::read_png(&dir.join("history.png"), &p).unwrap().unwrap();
        assert_eq!(history.scene, "Караваны: история атак");
        assert_eq!(history.target, None);
        assert_eq!(history.measurement, None);
        for path in ["result.png", "pre.png", "directory.png"] {
            assert!(reader::read_png(&dir.join(path), &p).unwrap().is_none_or(|f| f.scene != history.scene));
        }
    }
}
