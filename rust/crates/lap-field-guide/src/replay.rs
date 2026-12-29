//! Offline interpretation of *two independently supplied captures*. This module
//! owns no emulator, input capability, scheduler, retries, or mutable job state.
//! An expected after-panel is consistent with a flow; it does not prove which
//! account, event, or input caused a transition.
use crate::{Finding, Target};

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum ReplayState {
    IncompatibleFrames,
    NoCandidate,
    Ambiguous,
    UnsupportedCandidate,
    ReceiptNotEstablished,
    StillVisible,
    ExpectedPanelMissing,
    ExpectedPanelObserved,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum ReplayEvent {
    CandidateLocated,
    SimulatedIntentOnly,
    ReceiptPanelObserved,
    StopWithoutRetry,
}

pub struct ReplayReport {
    pub state: ReplayState,
    pub message: &'static str,
    /// Inspection only: never convert this value into a touch or route it to a
    /// device/Telegram. Coordinates refer only to the supplied before-image.
    pub simulated_target: Option<Target>,
    pub events: Vec<ReplayEvent>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flow {
    Timber,
    Daily,
    PersonalOperation,
    Residence,
}
fn flow(f: &Finding) -> Option<Flow> {
    let label = f.target.as_ref()?.label;
    match (f.scene, label) {
        ("Город · древесина", "Метка древесины") => Some(Flow::Timber),
        ("Ежедневные задания", "Claim · награда за выполненное задание") => {
            Some(Flow::Daily)
        }
        ("Личные тайные операции", "Забрать награду за личную операцию") => {
            Some(Flow::PersonalOperation)
        }
        ("Резиденция: назначения выживших", "Быстрая отправка") => {
            Some(Flow::Residence)
        }
        _ => None,
    }
}
fn receipt(f: &Finding) -> Option<Flow> {
    if f.target.is_some() {
        return None;
    }
    match f.scene {
        "Награды тайной операции" => Some(Flow::PersonalOperation),
        "Выжившие распределены" => Some(Flow::Residence),
        _ => None,
    }
}
fn held(state: ReplayState, message: &'static str) -> ReplayReport {
    ReplayReport {
        state,
        message,
        simulated_target: None,
        events: vec![ReplayEvent::StopWithoutRetry],
    }
}

/// No confidence multiplication, guessing, queued actions, or retry on a
/// missing/ambiguous receipt. `before` and `after` must be findings from
/// separate analyses, using the same output scale, orientation, and locale.
pub fn compare(
    before: &[Finding],
    after: &[Finding],
    before_size: (u32, u32),
    after_size: (u32, u32),
) -> ReplayReport {
    let (w, h) = before_size;
    if before_size != after_size || w == 0 || h == 0 || w > 8192 || h > 8192 {
        return held(
            ReplayState::IncompatibleFrames,
            "Снимки должны иметь одинаковые ненулевые размеры и ориентацию. Повтора не будет.",
        );
    }
    if before.len() > 32 || after.len() > 32 {
        return held(
            ReplayState::Ambiguous,
            "Слишком много совпадений; пара кадров неоднозначна.",
        );
    }
    let mut candidates = before.iter().filter(|f| f.target.is_some());
    let Some(first) = candidates.next() else {
        return held(
            ReplayState::NoCandidate,
            "На первом снимке нет однозначной поддерживаемой цели.",
        );
    };
    if candidates.next().is_some() || before.iter().any(|f| receipt(f).is_some()) {
        return held(
            ReplayState::Ambiguous,
            "На первом снимке несколько целей или уже виден результат. Действие не моделировалось.",
        );
    }
    let Some(which) = flow(first) else {
        return held(
            ReplayState::UnsupportedCandidate,
            "Для этой цели нет сценария сравнения кадров.",
        );
    };
    let t = first.target.as_ref().expect("checked above");
    if t.x >= w || t.y >= h {
        return held(
            ReplayState::IncompatibleFrames,
            "Цель выходит за границы первого снимка.",
        );
    }
    // Resource marks can disappear after a pan, and daily rows can scroll off
    // screen. Neither is evidence for a claim or balance increase.
    match which {
        Flow::Timber => return held(ReplayState::ReceiptNotEstablished,"Древесина найдена, но подтверждённого признака её зачисления пока нет. Исчезновение метки не засчитано; нажатий и повторов нет."),
        Flow::Daily => return held(ReplayState::ReceiptNotEstablished,"Доступную награду за задание видно, но нет проверенного результата именно этой строки. Другой сундук или исчезновение строки не считается получением."),
        _ => {}
    }
    let mut rs = after.iter().filter_map(receipt);
    let next = rs.next();
    let another = rs.next().is_some();
    let targets = after.iter().filter(|f| f.target.is_some()).count();
    let (state, message) = if another
        || (next.is_some() && (next != Some(which) || targets != 0))
        || targets > 1
    {
        (ReplayState::Ambiguous,"Второй снимок содержит противоречивые цели или результат другого сценария. Связь между кадрами не подтверждена.")
    } else if next == Some(which) {
        let detail = match which {
            Flow::Residence => "Виден экран назначения и затем явное сообщение о распределении выживших. Пара согласуется со сценарием; живое действие и аккаунт не проверялись.",
            Flow::PersonalOperation => "После доступной личной операции распознан отчёт тайной операции с наградами. Это совместимые экраны, но отчёт не доказывает, какая карточка была нажата и что начислено аккаунту.",
            _=>unreachable!()
        };
        (ReplayState::ExpectedPanelObserved, detail)
    } else if after.iter().any(|f| flow(f) == Some(which)) {
        (
            ReplayState::StillVisible,
            "Цель снова видна. Подтверждения результата нет, повторное действие не моделируется.",
        )
    } else {
        (ReplayState::ExpectedPanelMissing,"Ожидаемое сообщение или отчёт не распознаны. Другая картинка сама по себе не подтверждает результат.")
    };
    if state == ReplayState::Ambiguous {
        return held(state, message);
    }
    let mut events = vec![
        ReplayEvent::CandidateLocated,
        ReplayEvent::SimulatedIntentOnly,
    ];
    if state == ReplayState::ExpectedPanelObserved {
        events.push(ReplayEvent::ReceiptPanelObserved);
    }
    events.push(ReplayEvent::StopWithoutRetry);
    ReplayReport {
        state,
        message,
        simulated_target: Some(Target {
            x: t.x,
            y: t.y,
            label: t.label,
        }),
        events,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn f(scene: &'static str, label: Option<&'static str>) -> Finding {
        Finding {
            scene,
            detail: "",
            target: label.map(|l| Target {
                x: 32,
                y: 200,
                label: l,
            }),
        }
    }
    fn run(b: &[Finding], a: &[Finding]) -> ReplayReport {
        compare(b, a, (400, 800), (400, 800))
    }
    fn surv() -> Finding {
        f("Резиденция: назначения выживших", Some("Быстрая отправка"))
    }
    fn cov() -> Finding {
        f(
            "Личные тайные операции",
            Some("Забрать награду за личную операцию"),
        )
    }
    #[test]
    fn exact_survivor_toast_and_report_are_recognized() {
        for (start, end) in [
            (surv(), "Выжившие распределены"),
            (cov(), "Награды тайной операции"),
        ] {
            let r = run(&[start], &[f(end, None)]);
            assert_eq!(r.state, ReplayState::ExpectedPanelObserved);
            assert!(r.simulated_target.is_some());
            assert_eq!(
                r.events,
                vec![
                    ReplayEvent::CandidateLocated,
                    ReplayEvent::SimulatedIntentOnly,
                    ReplayEvent::ReceiptPanelObserved,
                    ReplayEvent::StopWithoutRetry
                ]
            );
        }
    }
    #[test]
    fn unchanged_missing_and_unrelated_frames_are_not_receipts() {
        assert_eq!(run(&[surv()], &[surv()]).state, ReplayState::StillVisible);
        assert_eq!(run(&[surv()], &[]).state, ReplayState::ExpectedPanelMissing);
        assert_eq!(
            run(&[cov()], &[f("Выжившие распределены", None)]).state,
            ReplayState::Ambiguous
        );
        assert_eq!(
            run(&[cov()], &[f("Просто другое окно", None)]).state,
            ReplayState::ExpectedPanelMissing
        );
    }
    #[test]
    fn avoid_claims_for_timber_or_daily_without_attributed_receipt() {
        for cf in [
            f("Город · древесина", Some("Метка древесины")),
            f(
                "Ежедневные задания",
                Some("Claim · награда за выполненное задание"),
            ),
        ] {
            let r = run(&[cf], &[f("Награды тайной операции", None)]);
            assert_eq!(r.state, ReplayState::ReceiptNotEstablished);
            assert!(r.simulated_target.is_none());
            assert_eq!(r.events, vec![ReplayEvent::StopWithoutRetry]);
        }
    }
    #[test]
    fn ambiguities_and_geometry_mismatch_stop() {
        assert_eq!(run(&[cov(), surv()], &[]).state, ReplayState::Ambiguous);
        assert_eq!(
            run(
                &[cov()],
                &[
                    f("Награды тайной операции", None),
                    f("Награды тайной операции", None)
                ]
            )
            .state,
            ReplayState::Ambiguous
        );
        assert_eq!(
            run(&[surv()], &[f("Выжившие распределены", None), cov()]).state,
            ReplayState::Ambiguous
        );
        assert_eq!(run(&[], &[]).state, ReplayState::NoCandidate);
        assert_eq!(
            compare(&[surv()], &[], (400, 801), (400, 800)).state,
            ReplayState::IncompatibleFrames
        );
        assert_eq!(
            compare(&[surv()], &[], (10, 10), (10, 10)).state,
            ReplayState::IncompatibleFrames
        );
    }
    #[test]
    fn unknown_or_partial_labels_are_not_actions_or_proof() {
        assert_eq!(
            run(&[f("Резиденция: назначения выживших", Some("VIP"))], &[]).state,
            ReplayState::UnsupportedCandidate
        );
        assert_eq!(
            run(&[surv()], &[f("Выжившие", None)]).state,
            ReplayState::ExpectedPanelMissing
        );
        assert_eq!(
            run(&[surv(), f("Выжившие распределены", None)], &[]).state,
            ReplayState::Ambiguous
        );
    }
}
