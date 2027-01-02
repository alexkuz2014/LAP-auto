//! Offline interpretation of *two independently supplied captures*. This module
//! owns no emulator, input capability, scheduler, retries, or mutable job state.
//! An expected after-panel is consistent with a flow; it does not prove which
//! account, event, or input caused a transition.
use crate::{Finding, Target};

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum ReplayState {
    ModeledCollectionVerified,
    Cancelled,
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
    SandboxTapApplied,
    SandboxBalanceVerified,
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

fn single_tutorial(frame: &[Finding]) -> Result<Option<crate::tutorial::Stage>, ()> {
    match frame {
        [] => Ok(None),
        [f] => crate::tutorial::stage_of(f).map(Some).ok_or(()),
        _ => Err(()),
    }
}

/// Compare only two recognized clue classes, never an action, account or
/// chapter completion. Shared by Windows and Linux user-facing summaries.
pub fn tutorial_pair_message(
    before: Option<crate::tutorial::Stage>,
    after: Option<crate::tutorial::Stage>,
) -> &'static str {
    match (before, after) {
        (Some(a), Some(b)) if a == b => "На обоих кадрах виден один тип подсказки. Завершение обучения не подтверждено.",
        (Some(_), Some(_)) => "На кадрах видны разные типы подсказок. Действие игрока и завершение обучения не подтверждены.",
        (Some(_), None) => "На первом кадре подсказка распознана, на втором нет. Исчезновение подсказки не подтверждает завершение обучения.",
        (None, Some(_)) => "На втором кадре появилась распознанная подсказка. Предыдущий шаг и завершение обучения не подтверждены.",
        (None, None) => "Смену подсказки установить нельзя. Завершение обучения не подтверждено.",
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
    // A tutorial prompt has no touch target or reward receipt. A prior
    // actionable scenario must keep its own comparison rules; never treat
    // unrelated, ambiguous or synthetic label-only findings as tutorial steps.
    if let (Ok(a), Ok(b)) = (single_tutorial(before), single_tutorial(after)) {
        if a.is_some() || b.is_some() {
            return held(ReplayState::ReceiptNotEstablished, tutorial_pair_message(a, b));
        }
    }
    // These are observations without actionable coordinates or a verified current
    // attempt key. Say exactly what the pair cannot establish, rather than
    // silently treating an archived victory or a disappearing card as success.
    if let [a]=before { if a.target.is_none() {
        let detail=match a.scene {
            "Караваны: история атак"|"Чужие караваны: список"|"Караван: карточка груза"=>
                Some(if after.len()==1 && after[0].scene=="Караваны: история атак"{
                    "Виден архив боёв караванов. Даже датированная победа в списке не подтверждает текущий налёт: его цель и отчёт не связаны. Добыча не засчитана."
                }else{"Два снимка не подтверждают результат этого ограбления. Предложенный груз, исчезнувшая карточка или общий экран наград не являются квитанцией текущей атаки."}),
            "Карта королевства: добыча тайной операции"|"Тайная операция: фрагмент карточки добычи"=>Some("Карта или исчезновение сундука не подтверждают чужого владельца, завершение налёта или получение добычи. Требуется отчёт по той же операции."),
            "Мировой сбор · карточка точки"=>Some("Открытая точка и её запас не подтверждают возвращение отряда или прирост на базе. Сбор не засчитан; повторный поход не предлагается."),
            "Главарь воров: карточка штурма" if a.measurement.is_none() =>
                Some(if matches!(after, [f] if f.scene == "Почта: отчёт о бое с главарём воров" && f.target.is_none() && f.measurement.is_none()) {
                    "Сначала видна карточка главаря, затем — почтовый отчёт о групповом бое. Связь отчёта с этим штурмом не установлена. Добыча и состояние отряда не засчитаны."
                } else {
                    "Карточка главаря показывает предложение штурма, а не его результат. Исчезновение карточки не подтверждает победу, начисление добычи или гибель отряда."
                }),
            "Почта: отчёт о бое с главарём воров" if a.measurement.is_none() =>
                Some("Первый кадр уже содержит почтовый отчёт о групповом бое. По следующему кадру нельзя установить исход нового боя или готовность отряда."),
            "Охота на воров: экран поиска"|"Поиск вора: обзор события"=>Some("Экран события не доказывает исход конкретной атаки или гибель отряда. Для повтора недостаточно наблюдений."),
            _=>None,
        };
        if let Some(message)=detail {return held(ReplayState::ReceiptNotEstablished,message);}
    }}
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
            measurement:None,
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
    fn tutorial_pairs_need_exact_clues_and_never_report_receipt_or_touch() {
        use crate::tutorial::Stage;
        let finding = |s: Stage| Finding {scene:s.label_ru(),detail:s.guidance_ru(),target:None,measurement:None};
        let prep = finding(Stage::MedicineObjective);
        let wait = finding(Stage::MedicineWait);
        for (before, after, hint) in [
            (vec![prep],vec![prep],"один тип"),
            (vec![prep],vec![wait],"разные типы"),
            (vec![prep], vec![], "Исчезновение"),
            (vec![], vec![wait], "Предыдущий шаг"),
        ] {
            let r=run(&before,&after);
            assert_eq!(r.state,ReplayState::ReceiptNotEstablished);
            assert!(r.message.contains(hint) && r.message.contains("обучения"));
            assert!(r.simulated_target.is_none());
            assert_eq!(r.events,[ReplayEvent::StopWithoutRetry]);
        }
        let fake=Finding{detail:"unexpected text",..prep};
        assert_eq!(run(&[fake],&[]).state,ReplayState::NoCandidate);
        assert_eq!(run(&[prep,wait],&[wait]).state,ReplayState::NoCandidate);
        assert_eq!(run(&[surv()],&[wait]).state,ReplayState::ExpectedPanelMissing);
        assert_eq!(compare(&[prep],&[wait],(320,640),(720,1280)).state,ReplayState::IncompatibleFrames);
    }
    #[test]
    fn boss_thief_card_and_archived_mail_never_certify_the_current_fight() {
        let card = f("Главарь воров: карточка штурма", None);
        let mail = f("Почта: отчёт о бое с главарём воров", None);
        for (start, end, why) in [
            (vec![card], vec![mail], "Связь отчёта"),
            (vec![card], vec![], "Исчезновение"),
            (vec![card], vec![card], "предложение"),
            (vec![mail], vec![mail], "уже содержит"),
        ] {
            let r = run(&start, &end);
            assert_eq!(r.state, ReplayState::ReceiptNotEstablished);
            assert_eq!(r.events, [ReplayEvent::StopWithoutRetry]);
            assert!(r.message.contains(why) && r.simulated_target.is_none());
        }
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

// This local viewport is purpose-built for demonstrating the workflow. It
// contains an original icon, layout-text annotations and seven-segment counters,
// not a game client. There is deliberately no constructor for a real device.
use crate::{Frame, Word};
const VW: u32 = 592;
const VH: u32 = 1000;
const WALLET_X: u32 = 22;
const STOCK_X: u32 = 147;
const CY: u32 = 24;
const OFF: [u8; 3] = [32, 35, 38];
const ON: [u8; 3] = [173, 232, 186];
const SEGMENTS: [(u32, u32); 7] = [(4, 0), (8, 3), (8, 9), (4, 12), (0, 9), (0, 3), (4, 6)];
const DIGITS: [u8; 10] = [
    0b0111111, 0b0000110, 0b1011011, 0b1001111, 0b1100110, 0b1101101, 0b1111101, 0b0000111,
    0b1111111, 0b1101111,
];
struct View {
    rgba: Vec<u8>,
    words: Vec<Word>,
    rev: u32,
}
impl View {
    fn frame(&self) -> Frame<'_> {
        Frame {
            width: VW,
            height: VH,
            rgba: &self.rgba,
            words: &self.words,
        }
    }
}
struct Sandbox {
    revision: u32,
    stock: u32,
    wallet: u32,
    x: u32,
    y: u32,
    touched: bool,
    modal: bool,
    known_layout: bool,
}
fn put(buf: &mut [u8], x: u32, y: u32, c: [u8; 3]) {
    let i = ((y * VW + x) * 4) as usize;
    buf[i..i + 3].copy_from_slice(&c);
    buf[i + 3] = 255;
}
fn draw_counter(a: &mut [u8], x: u32, n: u32) {
    for d in 0..4 {
        let dig = (n / 10u32.pow(3 - d) % 10) as usize;
        for (i, &(dx, dy)) in SEGMENTS.iter().enumerate() {
            let color = if DIGITS[dig] & (1 << i) != 0 { ON } else { OFF };
            for yy in 0..2 {
                for xx in 0..2 {
                    put(a, x + 16 * d + dx + xx, CY + dy + yy, color);
                }
            }
        }
    }
}
/// Read what the viewport actually rendered, not its private balance fields.
fn counter(f: &Frame<'_>, x: u32) -> Option<u32> {
    let mut value = 0;
    for d in 0..4 {
        let mut mask = 0u8;
        for (i, &(dx, dy)) in SEGMENTS.iter().enumerate() {
            match f.pixel(x + 16 * d + dx, CY + dy)? {
                ON => mask |= 1 << i,
                OFF => {}
                _ => return None,
            }
        }
        let count = DIGITS.iter().position(|v| *v == mask)? as u32;
        value = value * 10 + count;
    }
    Some(value)
}
fn annotation(text: &str, x: u32, y: u32, w: u32) -> Word {
    Word {
        text: text.to_owned(),
        x,
        y,
        w,
        h: 12,
        confidence: 100.0,
    }
}
impl Sandbox {
    fn new(x: u32, y: u32) -> Self {
        Self {
            revision: 1,
            stock: 375,
            wallet: 1200,
            x,
            y,
            touched: false,
            modal: false,
            known_layout: true,
        }
    }
    fn capture(&self) -> View {
        let mut rgba = vec![0; (VW * VH * 4) as usize];
        for p in rgba.chunks_exact_mut(4) {
            p.copy_from_slice(&[42, 47, 44, 255]);
        }
        draw_counter(&mut rgba, WALLET_X, self.wallet);
        draw_counter(&mut rgba, STOCK_X, self.stock);
        let mut words = vec![
            annotation("Мир", 520, 920, 36),
            annotation("Почта", 510, 760, 50),
        ];
        if self.known_layout {
            words.push(annotation("Лесопилка", self.x - 30, self.y + 46, 60));
            if self.stock > 0 {
                // Hand-authored geometric badge. The detector must rediscover
                // its position; no target coordinate is passed to the agent.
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
                        put(
                            &mut rgba,
                            (self.x as i32 + dx) as u32,
                            (self.y as i32 + dy) as u32,
                            c,
                        );
                    }
                }
            }
        }
        if self.modal {
            words.push(annotation("Купить", 231, 560, 56));
        }
        View {
            rgba,
            words,
            rev: self.revision,
        }
    }
    /// Single-use command with revision check & shape hit-testing. A retry or
    /// miss cannot collect, spend, or act on another widget.
    fn apply(&mut self, command: SandboxTap) -> bool {
        if self.touched
            || self.modal
            || !self.known_layout
            || self.stock == 0
            || command.revision != self.revision
            || command.label != "Метка древесины"
            || command.x >= VW
            || command.y >= VH
        {
            return false;
        }
        let dx = self.x.abs_diff(command.x);
        let dy = self.y.abs_diff(command.y);
        if dx * dx + dy * dy > 12 * 12 {
            return false;
        }
        let Some(next) = self.wallet.checked_add(self.stock).filter(|n| *n < 10_000) else {
            return false;
        };
        self.wallet = next;
        self.stock = 0;
        self.touched = true;
        self.revision += 1;
        true
    }
}
struct SandboxTap {
    revision: u32,
    x: u32,
    y: u32,
    label: &'static str,
}
fn sandbox_run(s: &mut Sandbox, mut cancelled: impl FnMut() -> bool) -> ReplayReport {
    if cancelled() {
        return held(
            ReplayState::Cancelled,
            "Локальная демонстрация отменена до касания.",
        );
    }
    let before = s.capture();
    let f = before.frame();
    let Some(found) = crate::inspect(&f) else {
        return held(
            ReplayState::NoCandidate,
            "Лесопилка не распознана. Касания не было.",
        );
    };
    if flow(&found) != Some(Flow::Timber) {
        return held(
            ReplayState::UnsupportedCandidate,
            "Тип цели не подходит для демонстрационной лесопилки.",
        );
    }
    let Some(t) = found.target else {
        return held(ReplayState::NoCandidate, "Нет подтверждённой цели.");
    };
    let (Some(wallet), Some(stock)) = (counter(&f, WALLET_X), counter(&f, STOCK_X)) else {
        return held(
            ReplayState::ExpectedPanelMissing,
            "Не удалось считать оба исходных счётчика; касания не было.",
        );
    };
    if stock == 0 || wallet.checked_add(stock).is_none_or(|n| n >= 10_000) {
        return held(
            ReplayState::ExpectedPanelMissing,
            "Некорректны исходные счётчики; касания не было.",
        );
    }
    if cancelled() {
        return held(
            ReplayState::Cancelled,
            "Локальная демонстрация отменена до касания.",
        );
    }
    if !s.apply(SandboxTap {
        revision: before.rev,
        x: t.x,
        y: t.y,
        label: t.label,
    }) {
        return held(
            ReplayState::Ambiguous,
            "Локальный экран отклонил устаревшую цель или промах; повтора нет.",
        );
    }
    let post = s.capture();
    let after = post.frame();
    let verified = post.rev == before.rev + 1
        && counter(&after, WALLET_X) == Some(wallet + stock)
        && counter(&after, STOCK_X) == Some(0)
        && crate::inspect(&after).as_ref().and_then(flow) != Some(Flow::Timber);
    if !verified {
        return ReplayReport{state:ReplayState::ExpectedPanelMissing,message:"Одно касание выполнено только на учебном экране, но точное зачисление не подтверждено. Повторять нельзя.",
            simulated_target:None,events:vec![ReplayEvent::CandidateLocated,ReplayEvent::SandboxTapApplied,ReplayEvent::StopWithoutRetry]};
    }
    ReplayReport{state:ReplayState::ModeledCollectionVerified,
        message:"Только локальная модель: бот сам нашёл лесопилку и забрал 375 древесины одним касанием. На новом кадре запас 375 → 0, баланс 1 200 → 1 575. Игра и аккаунт не затрагивались.",
        simulated_target:None,events:vec![ReplayEvent::CandidateLocated,ReplayEvent::SandboxTapApplied,ReplayEvent::SandboxBalanceVerified,ReplayEvent::StopWithoutRetry]}
}
/// Execute exactly one bounded collection in the built-in virtual town.
/// This is separate from compare(), which cannot mutate anything.
pub fn run_demo() -> ReplayReport {
    run_demo_with_cancel(|| false)
}
pub fn run_demo_with_cancel(cancelled: impl FnMut() -> bool) -> ReplayReport {
    sandbox_run(&mut Sandbox::new(280, 356), cancelled)
}
#[cfg(test)]
mod sandbox_tests {
    use super::*;
    #[test]
    fn real_detector_finds_relocated_badges_and_one_input_changes_rendered_totals() {
        for (x, y) in [(240, 318), (385, 510), (196, 587)] {
            let mut s = Sandbox::new(x, y);
            let r = sandbox_run(&mut s, || false);
            assert_eq!(r.state, ReplayState::ModeledCollectionVerified);
            assert_eq!(s.revision, 2);
            assert_eq!(
                r.events
                    .iter()
                    .filter(|e| **e == ReplayEvent::SandboxTapApplied)
                    .count(),
                1
            );
            let after = s.capture();
            assert_eq!(counter(&after.frame(), WALLET_X), Some(1575));
            assert_ne!(
                sandbox_run(&mut s, || false).state,
                ReplayState::ModeledCollectionVerified
            );
            assert_eq!(s.revision, 2);
        }
    }
    #[test]
    fn cancelled_or_paid_or_unknown_city_never_taps() {
        let mut s = Sandbox::new(310, 320);
        let mut calls = 0;
        assert_eq!(
            sandbox_run(&mut s, || {
                calls += 1;
                calls == 2
            })
            .state,
            ReplayState::Cancelled
        );
        s.modal = true;
        assert_eq!(
            sandbox_run(&mut s, || false).state,
            ReplayState::NoCandidate
        );
        s.modal = false;
        s.known_layout = false;
        assert_eq!(
            sandbox_run(&mut s, || false).state,
            ReplayState::NoCandidate
        );
        assert_eq!((s.touched, s.wallet, s.stock), (false, 1200, 375));
    }
    #[test]
    fn stale_revision_wrong_label_and_hit_miss_cannot_collect() {
        let mut s = Sandbox::new(260, 300);
        for (revision, x, y, label) in [
            (0, 260, 300, "Метка древесины"),
            (1, 270, 312, "Метка древесины"),
            (1, 260, 300, "VIP"),
            (1, u32::MAX, 300, "Метка древесины"),
        ] {
            assert!(!s.apply(SandboxTap {
                revision,
                x,
                y,
                label
            }));
        }
        assert_eq!((s.revision, s.wallet, s.stock), (1, 1200, 375));
    }
    #[test]
    fn corrupted_counter_cannot_be_a_receipt() {
        let mut v = Sandbox::new(300, 400).capture();
        put(
            &mut v.rgba,
            WALLET_X + SEGMENTS[0].0,
            CY + SEGMENTS[0].1,
            [255, 0, 0],
        );
        assert_eq!(counter(&v.frame(), WALLET_X), None);
    }
}


#[cfg(test)]
mod expedition_pairs {
    use super::*;
    fn obs(scene:&'static str)->Finding{Finding{scene,detail:"",measurement:None,target:None}}
    #[test] fn archive_or_disappearing_chest_is_not_a_completed_action(){
        for (start,end) in [
            ("Караван: карточка груза","Караваны: история атак"),
            ("Карта королевства: добыча тайной операции","Награды тайной операции"),
            ("Мировой сбор · карточка точки","Мировой сбор · карточка точки"),
            ("Охота на воров: экран поиска","Поиск вора: обзор события")
        ]{
            let report=compare(&[obs(start)],&[obs(end)],(480,854),(480,854));
            assert_eq!(report.state,ReplayState::ReceiptNotEstablished);
            assert!(report.simulated_target.is_none());
            assert_eq!(report.events,vec![ReplayEvent::StopWithoutRetry]);
        }
    }
}
