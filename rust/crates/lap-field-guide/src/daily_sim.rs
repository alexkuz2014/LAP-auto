//! Stateful, isolated daily-claim demonstration. Not an Android adapter.
//! The real game recognizer consumes original synthetic pixels and simulated
//! OCR observations; the simulator alone owns the click and the points ledger.
use crate::{daily, Frame, Target, Word};
use std::sync::atomic::{AtomicBool, Ordering};
const W: u32 = 548;
const H: u32 = 966;
const REWARD: u16 = 5;
const BG: [u8; 3] = [230, 235, 239];
const CLAIM: [u8; 3] = [115, 181, 57];
const COUNTER_ZERO: [u8; 3] = [25, 38, 63];
const COUNTER_ONE: [u8; 3] = [91, 222, 234];

#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Scene {
    Daily,
    Unknown,
}
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Availability {
    Ready,
    Claimed,
    Incomplete,
    WrongColor,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Counters {
    points: u16,
    claimed: u16,
    clicks: u16,
}
struct Panel {
    scene: Scene,
    availability: Availability,
    generation: u64,
    shift: u32,
    counters: Counters,
}
struct Capture {
    generation: u64,
    rgba: Vec<u8>,
    words: Vec<Word>,
}
impl Capture {
    fn frame(&self) -> Frame<'_> {
        Frame {
            width: W,
            height: H,
            rgba: &self.rgba,
            words: &self.words,
        }
    }

    fn target(&self) -> Option<Target> {
        let f = daily::inspect(&self.frame())?;
        if f.scene != "Ежедневные задания" {
            return None;
        }
        f.target
            .filter(|t| t.label == "Claim · награда за выполненное задание")
    }

    fn receipt_badge(&self, target: Target) -> bool {
        let f = self.frame();
        let Some(left) = target.x.checked_sub(18) else {
            return false;
        };
        let Some(top) = target.y.checked_sub(3) else {
            return false;
        };
        // Explicit model receipt badge replaces the original claim button.
        // Reading it prevents treating just a vanished target as success.
        f.pixel(left, target.y + 4) == Some([96, 138, 84])
            && f.pixel(target.x + 2, top) == Some([96, 138, 84])
    }

    /// The three independent model counters are drawn in the test-only
    /// footer. Decode pixels, not a pointer to Panel or its hidden ledger.
    fn displayed_counters(&self) -> Option<Counters> {
        let frame = self.frame();
        let decode = |top: u32| -> Option<u16> {
            let mut value = 0u16;
            for k in 0..16 {
                let x = 40 + k * 18;
                let b = frame.pixel(x + 4, top + 4)?;
                if b == COUNTER_ONE {
                    value |= 1u16 << k;
                } else if b != COUNTER_ZERO {
                    return None;
                }
                if frame.pixel(x + 7, top + 7) != Some(b) {
                    return None;
                }
            }
            Some(value)
        };
        Some(Counters {
            points: decode(866)?,
            claimed: decode(892)?,
            clicks: decode(918)?,
        })
    }
}
fn rect(img: &mut [u8], x: u32, y: u32, w: u32, h: u32, color: [u8; 3]) {
    for yy in y..y + h {
        for xx in x..x + w {
            let i = ((yy * W + xx) * 4) as usize;
            img[i..i + 3].copy_from_slice(&color);
        }
    }
}
fn word(s: &str, x: u32, y: u32, w: u32, h: u32) -> Word {
    Word {
        text: s.to_owned(),
        x,
        y,
        w,
        h,
        confidence: 97.0,
    }
}
fn counter(img: &mut [u8], top: u32, n: u16) {
    for k in 0..16 {
        let color = if n & (1u16 << k) != 0 {
            COUNTER_ONE
        } else {
            COUNTER_ZERO
        };
        rect(img, 40 + k * 18, top, 10, 10, color);
    }
}
impl Panel {
    fn ready(points: u16, shift: u32) -> Self {
        Self {
            scene: Scene::Daily,
            availability: Availability::Ready,
            generation: 1,
            shift,
            counters: Counters {
                points,
                claimed: 0,
                clicks: 0,
            },
        }
    }
    fn capture(&self) -> Capture {
        let mut rgba = vec![255; (W * H * 4) as usize];
        rect(&mut rgba, 0, 0, W, H, BG);
        rect(&mut rgba, 17, 260, W - 34, 76, [219, 223, 227]);
        let mut words = vec![];
        if self.scene == Scene::Daily {
            rect(&mut rgba, 0, 55, 274, 62, [66, 81, 98]);
            rect(&mut rgba, 275, 55, 273, 62, [197, 205, 211]);
            let (y, offset) = (369 + self.shift, self.shift);
            words.extend([
                word("Daily", 92, 15, 70, 26),
                word("Quests", 171, 17, 92, 23),
                word("Main", 121, 84, 47, 16),
                word("Daily", 384, 81, 55, 23),
                word("Defeat", 35, y, 62, 20),
                word("Elite", 101, y, 39, 20),
                word("Blight", 146, y, 54, 20),
                word("1", 206, y, 7, 20),
                word("times", 220, y, 51, 20),
                word(
                    if self.availability == Availability::Incomplete {
                        "(0/1)"
                    } else {
                        "(1/1)"
                    },
                    277,
                    y,
                    49,
                    20,
                ),
            ]);
            rect(&mut rgba, 14, y - 10, W - 28, 113, [215, 220, 225]);
            let color = match self.availability {
                Availability::Ready | Availability::Incomplete => CLAIM,
                Availability::WrongColor => [72, 129, 223],
                Availability::Claimed => [155, 166, 171],
            };
            rect(&mut rgba, 372, 414 + offset, 143, 50, color);
            if self.availability == Availability::Claimed {
                // Independent simple tick; no Claim glyph. The completed row
                // remains completed after collecting, as in the actual game.
                rect(&mut rgba, 420, 438 + offset, 13, 5, [96, 138, 84]);
                rect(&mut rgba, 430, 432 + offset, 22, 5, [96, 138, 84]);
            } else {
                // Original abstract block lettering: a geometric test pattern
                // shaped like "Claim", no copied screenshot or game assets.
                for (x, y, w, h) in [
                    (414, 431, 11, 15),
                    (427, 430, 5, 16),
                    (434, 435, 10, 11),
                    (448, 429, 4, 4),
                    (449, 435, 2, 11),
                    (455, 435, 18, 11),
                ] {
                    rect(&mut rgba, x, y + offset, w, h, [240; 3]);
                }
                for (x, y, w, h) in [
                    (418, 435, 7, 6),
                    (437, 441, 4, 3),
                    (458, 438, 4, 7),
                    (466, 438, 4, 7),
                ] {
                    rect(&mut rgba, x, y + offset, w, h, color);
                }
            }
        } else {
            // Deliberately wrong screen: no recognizable title or tabs.
            rect(&mut rgba, 0, 55, W, 62, [250, 197, 143]);
        }
        counter(&mut rgba, 866, self.counters.points);
        counter(&mut rgba, 892, self.counters.claimed);
        counter(&mut rgba, 918, self.counters.clicks);
        Capture {
            generation: self.generation,
            rgba,
            words,
        }
    }
    /// The only action sink: private, in-memory simulation. An old generation,
    /// wrong scene, incomplete row or extra click cannot mutate the ledger.
    fn click(&mut self, generation: u64, target: Target) -> bool {
        if generation != self.generation
            || self.scene != Scene::Daily
            || self.availability != Availability::Ready
            || !(372..515).contains(&target.x)
            || !(414 + self.shift..464 + self.shift).contains(&target.y)
            || self.counters.claimed != 0
            || self.counters.clicks != 0
        {
            return false;
        }
        let Some(updated) = self.counters.points.checked_add(REWARD) else {
            return false;
        };
        let Some(next_generation) = self.generation.checked_add(1) else {
            return false;
        };
        self.counters.points = updated;
        self.counters.claimed = 1;
        self.counters.clicks = 1;
        self.availability = Availability::Claimed;
        self.generation = next_generation;
        true
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Result {
    Confirmed,
    CancelledBefore,
    CancelledAfter,
    Unknown,
    Stale,
    ClickRejected,
    Unverified,
}
impl Result {
    fn status(self) -> (bool, &'static str) {
        match self {
            Self::Confirmed=>(true,"Демо: выполнено одно касание Claim, начислено ровно 5 модельных очков, повторный сбор заблокирован."),
            Self::CancelledBefore=>(false,"Демо отменено до касания."),
            Self::CancelledAfter=>(false,"Демо остановлено после касания; результат не подтверждён."),
            Self::Unknown=>(false,"Демо: подходящая завершённая строка не найдена. Касания не было."),
            Self::Stale=>(false,"Демо: экран изменился, касания не было."),
            Self::ClickRejected=>(false,"Демо: симулятор отклонил касание."),
            Self::Unverified=>(false,"Демо: результат касания не подтверждён. Повторного касания не будет."),
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    BeforeCapture,
    BeforeRecheck,
    BeforeVerify,
}

/// A bounded recognizer → fresh capture → click → outcome loop, with at most
/// one invocation of the model's action sink. Hook used only by internal tests
/// to model cancellation, a different epoch, or an unexpected receipt.
fn execute(
    panel: &mut Panel,
    stop: &AtomicBool,
    mut hook: impl FnMut(Phase, &mut Panel),
) -> Result {
    let cancelled = || stop.load(Ordering::Acquire);
    hook(Phase::BeforeCapture, panel);
    if cancelled() {
        return Result::CancelledBefore;
    }
    let first = panel.capture();
    let Some(target) = first.target() else {
        return Result::Unknown;
    };
    let Some(before) = first.displayed_counters() else {
        return Result::Unknown;
    };
    if before.claimed != 0
        || before.clicks != 0
        || first.receipt_badge(target)
        || before.points.checked_add(REWARD).is_none()
    {
        return Result::Unknown;
    }
    hook(Phase::BeforeRecheck, panel);
    if cancelled() {
        return Result::CancelledBefore;
    }
    let fresh = panel.capture();
    if fresh.generation != first.generation
        || fresh.target() != Some(target)
        || fresh.displayed_counters() != Some(before)
    {
        return Result::Stale;
    }
    if cancelled() {
        return Result::CancelledBefore;
    }
    if !panel.click(fresh.generation, target) {
        return Result::ClickRejected;
    }
    hook(Phase::BeforeVerify, panel);
    if cancelled() {
        return Result::CancelledAfter;
    }
    let after = panel.capture();
    let expected = Counters {
        points: before.points + REWARD,
        claimed: 1,
        clicks: 1,
    };
    // Receipt requires the same expected scene, explicit one-shot claim
    // counters from the new *rendered* frame, and the missing old control.
    // Unknown screens or changed balances must never yield a success.
    if Some(after.generation) != fresh.generation.checked_add(1)
        || after.displayed_counters() != Some(expected)
        || !after.receipt_badge(target)
        || !daily::inspect(&after.frame())
            .is_some_and(|f| f.scene == "Ежедневные задания" && f.target.is_none())
    {
        return Result::Unverified;
    }
    // With no new target, the same control cannot be invoked again; no retry.
    if after.target().is_some() {
        return Result::Unverified;
    }
    Result::Confirmed
}

/// No external input, no device/API, no persistence. The starting balance and
/// task are intentionally fictional. The returned status explicitly says demo.
pub fn run_demo() -> (bool, &'static str) {
    let mut panel = Panel::ready(37, 23);
    let r = execute(&mut panel, &AtomicBool::new(false), |_, _| {});
    if r == Result::Confirmed {
        let settled = panel.capture().displayed_counters();
        let second = execute(&mut panel, &AtomicBool::new(false), |_, _| {});
        if second != Result::Unknown || panel.capture().displayed_counters() != settled {
            return Result::Unverified.status();
        }
    }
    r.status()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run(panel: &mut Panel) -> Result {
        execute(panel, &AtomicBool::new(false), |_, _| {})
    }
    #[test]
    fn genuine_one_click_and_exact_displayed_delta() {
        for shift in [0, 23, 113] {
            let mut p = Panel::ready(37, shift);
            let initial = p.capture();
            let target = initial.target().unwrap();
            assert_eq!(initial.displayed_counters().unwrap().points, 37);
            assert_eq!(run(&mut p), Result::Confirmed);
            let final_frame = p.capture();
            assert_eq!(
                final_frame.displayed_counters(),
                Some(Counters {
                    points: 42,
                    claimed: 1,
                    clicks: 1
                })
            );
            assert_eq!(final_frame.target(), None);
            assert!(!p.click(initial.generation, target)); // stale generation
            assert_eq!(run(&mut p), Result::Unknown); // fresh second invocation
            assert_eq!(p.counters.points, 42);
            assert_eq!(p.counters.clicks, 1);
        }
        assert_eq!(run_demo().0, true);
    }
    #[test]
    fn green_complete_row_required() {
        for a in [
            Availability::WrongColor,
            Availability::Incomplete,
            Availability::Claimed,
        ] {
            let mut p = Panel::ready(9, 0);
            p.availability = a;
            assert_eq!(run(&mut p), Result::Unknown);
            assert_eq!(p.counters.clicks, 0);
            assert_eq!(p.counters.points, 9);
        }
        let mut p = Panel::ready(9, 0);
        p.scene = Scene::Unknown;
        assert_eq!(run(&mut p), Result::Unknown);
        let mut p = Panel::ready(u16::MAX, 0);
        assert_eq!(run(&mut p), Result::Unknown);
        assert_eq!(p.counters.clicks, 0);
    }
    #[test]
    fn recheck_rejects_stale_scene_even_if_old_target_was_valid() {
        let mut p = Panel::ready(5, 0);
        let r = execute(&mut p, &AtomicBool::new(false), |phase, p| {
            if phase == Phase::BeforeRecheck {
                p.scene = Scene::Unknown;
                p.generation += 1;
            }
        });
        assert_eq!(r, Result::Stale);
        assert_eq!(p.counters.clicks, 0);
        let mut p = Panel::ready(5, 0);
        let r = execute(&mut p, &AtomicBool::new(false), |phase, p| {
            if phase == Phase::BeforeRecheck {
                p.shift = 30;
            }
        });
        assert_eq!(r, Result::Stale);
        assert_eq!(p.counters.clicks, 0);
    }
    #[test]
    fn cancel_before_capture_or_click_never_claims() {
        for boundary in [Phase::BeforeCapture, Phase::BeforeRecheck] {
            let mut p = Panel::ready(11, 0);
            let stop = AtomicBool::new(false);
            let r = execute(&mut p, &stop, |phase, _| {
                if phase == boundary {
                    stop.store(true, Ordering::Release)
                }
            });
            assert_eq!(r, Result::CancelledBefore);
            assert_eq!(p.counters.clicks, 0);
            assert_eq!(p.counters.points, 11);
        }
    }
    #[test]
    fn cancelled_after_click_and_wrong_receipt_are_not_success() {
        let mut p = Panel::ready(11, 0);
        let stop = AtomicBool::new(false);
        let r = execute(&mut p, &stop, |phase, _| {
            if phase == Phase::BeforeVerify {
                stop.store(true, Ordering::Release)
            }
        });
        assert_eq!(r, Result::CancelledAfter);
        assert_eq!(p.counters.clicks, 1);
        assert_eq!(run(&mut p), Result::Unknown);
        assert_eq!(p.counters.clicks, 1);
        let mut p = Panel::ready(11, 0);
        let r = execute(&mut p, &AtomicBool::new(false), |phase, p| {
            if phase == Phase::BeforeVerify {
                p.counters.points += 1;
            }
        });
        assert_eq!(r, Result::Unverified);
        assert_eq!(p.counters.clicks, 1);
        let mut p = Panel::ready(11, 0);
        let r = execute(&mut p, &AtomicBool::new(false), |phase, p| {
            if phase == Phase::BeforeVerify {
                p.scene = Scene::Unknown;
            }
        });
        assert_eq!(r, Result::Unverified);
        assert_eq!(p.counters.clicks, 1);
    }
    #[test]
    fn exact_points_without_visual_receipt_are_not_success() {
        let mut p = Panel::ready(11, 0);
        let r = execute(&mut p, &AtomicBool::new(false), |phase, p| {
            if phase == Phase::BeforeVerify {
                p.availability = Availability::WrongColor;
            }
        });
        assert_eq!(p.counters.points, 16);
        assert_eq!(r, Result::Unverified);
        assert_eq!(p.counters.clicks, 1);
    }
    #[test]
    fn direct_sink_rejects_non_target_or_extra_click() {
        let mut p = Panel::ready(1, 0);
        let fresh = p.capture();
        let mut t = fresh.target().unwrap();
        t.x = 1;
        assert!(!p.click(fresh.generation, t));
        assert_eq!(p.counters.clicks, 0);
        let exact = fresh.target().unwrap();
        assert!(p.click(fresh.generation, exact));
        assert!(!p.click(p.generation, exact));
        assert_eq!(p.counters.clicks, 1);
    }
}
