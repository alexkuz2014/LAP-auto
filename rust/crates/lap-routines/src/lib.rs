//! Bounded, offline routines for LAP's own synthetic training panel ONLY.
//! No game, Android, input injection, remote transport or generic action adapter.
use std::sync::Arc;

pub const WIDTH: usize = 64;
pub const HEIGHT: usize = 36;
const RGB_LEN: usize = WIDTH * HEIGHT * 3;
const PPM_HEADER: &[u8] = b"P6\n64 36\n255\n";

const OPEN: &[u8] = include_bytes!("../fixtures/open.ppm");
const REVIEW: &[u8] = include_bytes!("../fixtures/review.ppm");
const DONE: &[u8] = include_bytes!("../fixtures/done.ppm");
const BLOCKED: &[u8] = include_bytes!("../fixtures/blocked.ppm");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Open,
    Review,
    Done,
    Blocked,
    Unknown,
}

/// Compare the complete RGB image, not a few ambiguous pixels or inferred UI
/// labels. Strict dimensions and exact bytes: an unfamiliar screen fails closed.
/// This is intentionally specific to the four supplied synthetic fixtures.
pub fn recognize(width: usize, height: usize, pixels: &[u8]) -> Screen {
    if width != WIDTH || height != HEIGHT || pixels.len() != RGB_LEN {
        return Screen::Unknown;
    }
    for (screen, ppm) in [
        (Screen::Open, OPEN),
        (Screen::Review, REVIEW),
        (Screen::Done, DONE),
        (Screen::Blocked, BLOCKED),
    ] {
        if ppm.starts_with(PPM_HEADER) && ppm.get(PPM_HEADER.len()..) == Some(pixels) {
            return screen;
        }
    }
    Screen::Unknown
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile(String);

impl Profile {
    pub fn new(alias: &str) -> Result<Self, &'static str> {
        if alias.is_empty()
            || alias.len() > 24
            || !alias
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        {
            return Err("profile must be 1–24 ASCII letters, digits, '_' or '-'");
        }
        Ok(Self(alias.to_owned()))
    }

    pub fn alias(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Consent {
    ObserveOnly,
    SyntheticActions,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scenario {
    Normal,
    Blocked,
    Unknown,
    Missing,
    Delayed,
    Stalled,
    BlockedAfterOpen,
}

impl Scenario {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "normal" => Self::Normal,
            "blocked" => Self::Blocked,
            "unknown" => Self::Unknown,
            "missing" => Self::Missing,
            "delayed" => Self::Delayed,
            "stalled" => Self::Stalled,
            "blocked-after-open" => Self::BlockedAfterOpen,
            _ => return None,
        })
    }
}

/// Actual RGB pixels produced by the local panel's renderer.
pub struct Frame {
    pixels: [u8; RGB_LEN],
}

impl Frame {
    pub fn rgb(&self) -> &[u8] {
        &self.pixels
    }

    pub fn screen(&self) -> Screen {
        recognize(WIDTH, HEIGHT, &self.pixels)
    }

    pub fn ppm(&self) -> Vec<u8> {
        let mut bytes = PPM_HEADER.to_vec();
        bytes.extend(self.pixels);
        bytes
    }
}

const BG: [u8; 3] = [22, 21, 28];
const BORDER: [u8; 3] = [84, 68, 91];
const TEXT: [u8; 3] = [249, 242, 238];
const BUTTON: [u8; 3] = [255, 166, 147];
const VIOLET: [u8; 3] = [204, 176, 247];
const WARN: [u8; 3] = [247, 201, 133];

fn fill(frame: &mut Frame, x: usize, y: usize, w: usize, h: usize, rgb: [u8; 3]) {
    for row in y..y + h {
        for col in x..x + w {
            let i = (row * WIDTH + col) * 3;
            frame.pixels[i..i + 3].copy_from_slice(&rgb);
        }
    }
}

fn glyph(c: char) -> [u8; 5] {
    match c {
        'A' => [2, 5, 7, 5, 5],
        'B' => [6, 5, 6, 5, 6],
        'C' => [3, 4, 4, 4, 3],
        'D' => [6, 5, 5, 5, 6],
        'E' => [7, 4, 6, 4, 7],
        'I' => [7, 2, 2, 2, 7],
        'K' => [5, 5, 6, 5, 5],
        'L' => [4, 4, 4, 4, 7],
        'N' => [5, 7, 7, 5, 5],
        'O' => [2, 5, 5, 5, 2],
        'P' => [6, 5, 6, 4, 4],
        'R' => [6, 5, 6, 5, 5],
        'T' => [7, 2, 2, 2, 2],
        'V' => [5, 5, 5, 5, 2],
        'W' => [5, 5, 7, 7, 5],
        _ => [0; 5],
    }
}

fn word(frame: &mut Frame, text: &str, x: usize, y: usize, rgb: [u8; 3]) {
    for (i, c) in text.chars().enumerate() {
        for (row, bits) in glyph(c).iter().enumerate() {
            for col in 0..3 {
                if bits & (1 << (2 - col)) != 0 {
                    fill(frame, x + i * 4 + col, y + row, 1, 1, rgb);
                }
            }
        }
    }
}

/// Render our own no-network training panel. The recognizer independently
/// checks the pixels against static, viewable PPM reference fixtures.
fn render(screen: Screen) -> Frame {
    let mut frame = Frame {
        pixels: [0; RGB_LEN],
    };
    fill(&mut frame, 0, 0, WIDTH, HEIGHT, BG);
    fill(&mut frame, 4, 3, 56, 1, BORDER);
    fill(&mut frame, 4, 11, 56, 1, BORDER);
    word(&mut frame, "TRAIN", 5, 5, TEXT);
    let (label, color, progress) = match screen {
        Screen::Open => ("OPEN", BUTTON, 0),
        Screen::Review => ("REVIEW", VIOLET, 1),
        Screen::Done => ("DONE", VIOLET, 2),
        Screen::Blocked => ("BLOCK", WARN, 0),
        Screen::Unknown => ("", WARN, 0),
    };
    fill(&mut frame, 4, 15, 56, 13, color);
    word(
        &mut frame,
        label,
        (WIDTH - (label.len() * 4).saturating_sub(1)) / 2,
        19,
        BG,
    );
    for i in 0..2 {
        fill(
            &mut frame,
            4 + i * 29,
            31,
            27,
            2,
            if i < progress { VIOLET } else { BORDER },
        );
    }
    frame
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    OpenChecklist,
    MarkReviewed,
}

/// Only this owned, in-memory panel can receive an action. There is deliberately
/// no trait, callback, input transport, arbitrary coordinates or OS handle in
/// the public API through which these actions could reach another application.
pub struct SyntheticPanel {
    profile: Profile,
    identity: Arc<()>,
    scene: Screen,
    scenario: Scenario,
    observations: u16,
    actions: u64,
}

impl SyntheticPanel {
    pub fn new(profile: Profile, scenario: Scenario) -> Self {
        Self {
            profile,
            identity: Arc::new(()),
            scene: if scenario == Scenario::Blocked {
                Screen::Blocked
            } else {
                Screen::Open
            },
            scenario,
            observations: 0,
            actions: 0,
        }
    }

    pub fn action_count(&self) -> u64 {
        self.actions
    }

    /// The current local RGB preview, independent of the job's mutation grant.
    /// No screenshots of the desktop or any external application are taken.
    pub fn preview(&self) -> Frame {
        let mut image = render(self.scene);
        if self.scenario == Scenario::Unknown {
            image.pixels[0] ^= 1;
        }
        image
    }

    fn observe(&mut self) -> Option<Frame> {
        self.observations = self.observations.saturating_add(1);
        if self.scenario == Scenario::Missing
            || (self.scenario == Scenario::Delayed && self.observations <= 2)
        {
            return None;
        }
        Some(self.preview())
    }

    fn apply(&mut self, action: Action) {
        self.actions = self.actions.saturating_add(1);
        self.scene = match (self.scene, action, self.scenario) {
            (Screen::Open, Action::OpenChecklist, Scenario::BlockedAfterOpen) => Screen::Blocked,
            (Screen::Open, Action::OpenChecklist, Scenario::Stalled) => Screen::Open,
            (Screen::Open, Action::OpenChecklist, _) => Screen::Review,
            (Screen::Review, Action::MarkReviewed, _) => Screen::Done,
            // A typed command on another screen cannot advance the local panel.
            (scene, _, _) => scene,
        };
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Inspect,
    Open,
    VerifyOpen,
    Review,
    VerifyReview,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    ScopeMismatch,
    UnknownScreen,
    Blocked,
    ObservationTimeout,
    VerificationTimeout,
    UnexpectedScreen { expected: Screen, actual: Screen },
    TickLimit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Running(Stage),
    Paused(Stage),
    Completed,
    Observed(Screen),
    Cancelled,
    Failed(Failure),
}

impl Status {
    pub fn is_terminal(self) -> bool {
        !matches!(self, Self::Running(_) | Self::Paused(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    max_ticks: u16,
    max_retries: u8,
}
impl Limits {
    pub fn new(max_ticks: u16, max_retries: u8) -> Result<Self, &'static str> {
        if !(1..=64).contains(&max_ticks) || max_retries > 8 {
            return Err("bounds are 1–64 active ticks and 0–8 retries per stage");
        }
        Ok(Self {
            max_ticks,
            max_retries,
        })
    }
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_ticks: 16,
            max_retries: 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tick {
    pub status: Status,
    pub ticks: u16,
    pub observation: Option<Screen>,
    pub action: Option<Action>,
}

pub struct Runner {
    profile: Profile,
    target: Arc<()>,
    status: Status,
    limits: Limits,
    ticks: u16,
    retries: u8,
}

impl Runner {
    /// Explicit one-run opt-in for this local profile and this exact panel.
    /// Grant is process-local, not persisted, and cannot be transferred.
    pub fn start(
        panel: &SyntheticPanel,
        profile: Profile,
        consent: Consent,
        limits: Limits,
    ) -> Result<Self, Failure> {
        if panel.profile != profile {
            return Err(Failure::ScopeMismatch);
        }
        Ok(Self {
            profile,
            target: panel.identity.clone(),
            status: Status::Running(match consent {
                Consent::ObserveOnly => Stage::Inspect,
                Consent::SyntheticActions => Stage::Open,
            }),
            limits,
            ticks: 0,
            retries: 0,
        })
    }

    pub fn status(&self) -> Status {
        self.status
    }

    pub fn pause(&mut self) {
        if let Status::Running(stage) = self.status {
            self.status = Status::Paused(stage);
        }
    }

    pub fn resume(&mut self) {
        if let Status::Paused(stage) = self.status {
            self.status = Status::Running(stage);
        }
    }

    pub fn cancel(&mut self) {
        if !self.status.is_terminal() {
            self.status = Status::Cancelled;
        }
    }

    fn snapshot(&self, observation: Option<Screen>, action: Option<Action>) -> Tick {
        Tick {
            status: self.status,
            ticks: self.ticks,
            observation,
            action,
        }
    }

    fn fail(&mut self, failure: Failure) {
        self.status = Status::Failed(failure);
    }

    fn advance(&mut self, status: Status) {
        self.status = status;
        self.retries = 0;
    }

    fn wait(&mut self, failure: Failure) {
        // Retry observing only; never retry a state-changing action blindly.
        self.retries += 1;
        if self.retries > self.limits.max_retries {
            self.fail(failure);
        }
    }

    /// One bounded, synchronous native iteration. The owned panel cannot change
    /// between observation and action through a second mutable borrow.
    pub fn tick(&mut self, panel: &mut SyntheticPanel) -> Tick {
        if self.status.is_terminal() {
            return self.snapshot(None, None);
        }
        if panel.profile != self.profile || !Arc::ptr_eq(&panel.identity, &self.target) {
            self.fail(Failure::ScopeMismatch);
            return self.snapshot(None, None);
        }
        let Status::Running(stage) = self.status else {
            return self.snapshot(None, None); // paused: no observations or mutations
        };
        if self.ticks >= self.limits.max_ticks {
            self.fail(Failure::TickLimit);
            return self.snapshot(None, None);
        }
        self.ticks += 1;
        let Some(frame) = panel.observe() else {
            self.wait(Failure::ObservationTimeout);
            return self.snapshot(None, None);
        };
        let observed = frame.screen();
        let mut action = None;
        match (stage, observed) {
            (_, Screen::Unknown) => self.fail(Failure::UnknownScreen),
            (_, Screen::Blocked) => self.fail(Failure::Blocked),
            (Stage::Inspect, scene) => self.advance(Status::Observed(scene)),
            (Stage::Open, Screen::Open) | (Stage::Review, Screen::Review)
                if self.ticks == self.limits.max_ticks =>
            {
                self.fail(Failure::TickLimit)
            }
            (Stage::Open, Screen::Open) => {
                panel.apply(Action::OpenChecklist);
                action = Some(Action::OpenChecklist);
                self.advance(Status::Running(Stage::VerifyOpen));
            }
            (Stage::VerifyOpen, Screen::Review) => self.advance(Status::Running(Stage::Review)),
            (Stage::VerifyOpen, Screen::Open) | (Stage::VerifyReview, Screen::Review) => {
                self.wait(Failure::VerificationTimeout);
            }
            (Stage::Review, Screen::Review) => {
                panel.apply(Action::MarkReviewed);
                action = Some(Action::MarkReviewed);
                self.advance(Status::Running(Stage::VerifyReview));
            }
            (Stage::VerifyReview, Screen::Done) => self.advance(Status::Completed),
            (stage, actual) => self.fail(Failure::UnexpectedScreen {
                expected: match stage {
                    Stage::Open => Screen::Open,
                    Stage::VerifyOpen | Stage::Review => Screen::Review,
                    Stage::VerifyReview => Screen::Done,
                    Stage::Inspect => unreachable!(),
                },
                actual,
            }),
        }
        self.snapshot(Some(observed), action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> Profile {
        Profile::new("local-test").unwrap()
    }

    fn panel(scenario: Scenario) -> SyntheticPanel {
        SyntheticPanel::new(profile(), scenario)
    }

    fn runner(panel: &SyntheticPanel, consent: Consent) -> Runner {
        Runner::start(panel, profile(), consent, Limits::default()).unwrap()
    }

    fn finish(runner: &mut Runner, panel: &mut SyntheticPanel) -> Vec<Tick> {
        let mut trail = Vec::new();
        for _ in 0..100 {
            if runner.status().is_terminal() {
                return trail;
            }
            trail.push(runner.tick(panel));
        }
        panic!("job did not terminate");
    }

    #[test]
    fn actual_rgb_frames_match_full_static_reference_and_reject_corruption() {
        for (screen, ppm) in [
            (Screen::Open, OPEN),
            (Screen::Review, REVIEW),
            (Screen::Done, DONE),
            (Screen::Blocked, BLOCKED),
        ] {
            let frame = render(screen);
            assert_eq!(frame.ppm(), ppm);
            assert_eq!(frame.screen(), screen);
            let mut corrupted = frame.pixels;
            corrupted[RGB_LEN - 1] ^= 1;
            assert_eq!(recognize(WIDTH, HEIGHT, &corrupted), Screen::Unknown);
            assert_eq!(recognize(HEIGHT, WIDTH, &frame.pixels), Screen::Unknown);
            assert_eq!(
                recognize(WIDTH, HEIGHT, &frame.pixels[..RGB_LEN - 1]),
                Screen::Unknown
            );
        }
    }

    #[test]
    fn real_panel_changes_then_verifies_each_result_without_duplicate_mutation() {
        let mut panel = panel(Scenario::Normal);
        let mut job = runner(&panel, Consent::SyntheticActions);
        let trail = finish(&mut job, &mut panel);
        assert_eq!(trail.len(), 4);
        assert_eq!(
            trail.iter().map(|t| t.observation).collect::<Vec<_>>(),
            vec![
                Some(Screen::Open),
                Some(Screen::Review),
                Some(Screen::Review),
                Some(Screen::Done)
            ]
        );
        assert_eq!(
            trail.iter().map(|t| t.action).collect::<Vec<_>>(),
            vec![
                Some(Action::OpenChecklist),
                None,
                Some(Action::MarkReviewed),
                None
            ]
        );
        assert_eq!(job.status(), Status::Completed);
        assert_eq!(panel.action_count(), 2);
        assert_eq!(panel.preview().screen(), Screen::Done);
        for _ in 0..10 {
            assert_eq!(job.tick(&mut panel).action, None);
        }
        assert_eq!(panel.action_count(), 2);
    }

    #[test]
    fn profile_and_exact_panel_binding_fail_closed_even_for_same_alias() {
        let mut target = panel(Scenario::Normal);
        assert!(matches!(
            Runner::start(
                &target,
                Profile::new("other").unwrap(),
                Consent::SyntheticActions,
                Limits::default()
            ),
            Err(Failure::ScopeMismatch)
        ));
        let mut job = runner(&target, Consent::SyntheticActions);
        let mut same_alias = panel(Scenario::Normal);
        assert_eq!(
            job.tick(&mut same_alias).status,
            Status::Failed(Failure::ScopeMismatch)
        );
        assert_eq!(target.action_count(), 0);
        assert_eq!(same_alias.action_count(), 0);
        assert_eq!(job.tick(&mut target).action, None);
    }

    #[test]
    fn observation_grant_does_not_apply_actions() {
        let mut panel = panel(Scenario::Normal);
        let mut job = runner(&panel, Consent::ObserveOnly);
        assert_eq!(job.tick(&mut panel).status, Status::Observed(Screen::Open));
        job.resume();
        assert_eq!(job.tick(&mut panel).action, None);
        assert_eq!(panel.action_count(), 0);
        assert_eq!(panel.preview().screen(), Screen::Open);
    }

    #[test]
    fn pause_does_not_read_or_mutate_and_resume_rechecks_pixels() {
        let mut panel = panel(Scenario::Normal);
        let mut job = runner(&panel, Consent::SyntheticActions);
        job.tick(&mut panel);
        assert_eq!(panel.action_count(), 1);
        let before = panel.observations;
        job.pause();
        for _ in 0..9 {
            assert_eq!(
                job.tick(&mut panel).status,
                Status::Paused(Stage::VerifyOpen)
            );
        }
        assert_eq!(panel.observations, before);
        assert_eq!(panel.action_count(), 1);
        job.resume();
        finish(&mut job, &mut panel);
        assert_eq!(job.status(), Status::Completed);
        assert_eq!(panel.action_count(), 2);

        let mut panel = SyntheticPanel::new(profile(), Scenario::Normal);
        let mut job = runner(&panel, Consent::SyntheticActions);
        job.tick(&mut panel);
        job.pause();
        panel.scene = Screen::Blocked; // synthetic operator changed the screen while paused
        job.resume();
        assert_eq!(
            job.tick(&mut panel).status,
            Status::Failed(Failure::Blocked)
        );
        assert_eq!(panel.action_count(), 1);
    }

    #[test]
    fn explicit_cancel_is_terminal_before_or_after_first_action() {
        for first_step in [false, true] {
            let mut panel = panel(Scenario::Normal);
            let mut job = runner(&panel, Consent::SyntheticActions);
            if first_step {
                job.tick(&mut panel);
            }
            job.pause();
            let before = panel.observations;
            job.cancel();
            job.resume();
            for _ in 0..5 {
                assert_eq!(job.tick(&mut panel).status, Status::Cancelled);
            }
            assert_eq!(panel.action_count(), u64::from(first_step));
            assert_eq!(panel.observations, before);
        }
    }

    #[test]
    fn blocked_and_unknown_frames_never_mutate() {
        for (scenario, failure) in [
            (Scenario::Blocked, Failure::Blocked),
            (Scenario::Unknown, Failure::UnknownScreen),
        ] {
            for consent in [Consent::ObserveOnly, Consent::SyntheticActions] {
                let mut panel = panel(scenario);
                let mut job = runner(&panel, consent);
                assert_eq!(job.tick(&mut panel).status, Status::Failed(failure));
                assert_eq!(panel.action_count(), 0);
            }
        }
    }

    #[test]
    fn bounded_observation_retries_recover_only_when_known_frame_returns() {
        let mut delayed = panel(Scenario::Delayed);
        let mut job = runner(&delayed, Consent::SyntheticActions);
        let trail = finish(&mut job, &mut delayed);
        assert_eq!(trail.len(), 6);
        assert!(trail[..2]
            .iter()
            .all(|t| t.action.is_none() && t.observation.is_none()));
        assert_eq!(job.status(), Status::Completed);
        assert_eq!(delayed.action_count(), 2);

        let mut missing = panel(Scenario::Missing);
        let mut job = runner(&missing, Consent::SyntheticActions);
        let trail = finish(&mut job, &mut missing);
        assert_eq!(trail.len(), 3);
        assert_eq!(job.status(), Status::Failed(Failure::ObservationTimeout));
        assert_eq!(missing.action_count(), 0);
    }

    #[test]
    fn unverified_or_blocked_action_never_repeats_or_falls_through() {
        for (scenario, failure, ticks) in [
            (Scenario::Stalled, Failure::VerificationTimeout, 4),
            (Scenario::BlockedAfterOpen, Failure::Blocked, 2),
        ] {
            let mut panel = panel(scenario);
            let mut job = runner(&panel, Consent::SyntheticActions);
            let trail = finish(&mut job, &mut panel);
            assert_eq!(trail.len(), ticks);
            assert_eq!(job.status(), Status::Failed(failure));
            assert_eq!(panel.action_count(), 1);
            assert_eq!(trail.iter().filter(|t| t.action.is_some()).count(), 1);
        }
    }

    #[test]
    fn global_budget_and_unexpected_known_screen_do_not_mutate() {
        let mut limited = panel(Scenario::Normal);
        let mut job = Runner::start(
            &limited,
            profile(),
            Consent::SyntheticActions,
            Limits::new(1, 8).unwrap(),
        )
        .unwrap();
        assert_eq!(
            job.tick(&mut limited).status,
            Status::Failed(Failure::TickLimit)
        );
        assert_eq!(limited.action_count(), 0);
        let mut panel = panel(Scenario::Normal);
        let mut job = runner(&panel, Consent::SyntheticActions);
        job.tick(&mut panel);
        job.tick(&mut panel);
        panel.scene = Screen::Done;
        assert_eq!(
            job.tick(&mut panel).status,
            Status::Failed(Failure::UnexpectedScreen {
                expected: Screen::Review,
                actual: Screen::Done
            })
        );
        assert_eq!(panel.action_count(), 1);
        assert!(Limits::new(65, 0).is_err());
        assert!(Limits::new(1, 9).is_err());
        assert!(Profile::new("").is_err());
        assert!(Profile::new("bad name").is_err());
    }
}
