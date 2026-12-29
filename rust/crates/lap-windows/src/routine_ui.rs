//! UI for the bounded runner on LAP's own training panel. No device controls,
//! network integration, input injection, profile persistence or thread.
use crate::design::{self, Icon};
use eframe::egui;
use lap_routines::{
    Consent, Failure, Limits, Profile, Runner, Scenario, Screen, Stage, Status, SyntheticPanel,
    Tick,
};
use std::time::Duration;

const TICK_SECONDS: f64 = 0.55;
// Resume is explicit after minimizing/leaving the lab, or a suspended render loop.
const DRAW_GAP: f64 = 2.0;

pub(super) struct RoutineUi {
    alias: String,
    approved: bool,
    scenario: Scenario,
    runner: Option<Runner>,
    panel: Option<SyntheticPanel>,
    last_tick: Option<Tick>,
    run_alias: Option<String>,
    run_consent: Option<Consent>,
    texture: Option<egui::TextureHandle>,
    painted: Option<Screen>,
    next_tick: f64,
    last_draw: Option<(u64, f64)>,
}

impl Default for RoutineUi {
    fn default() -> Self {
        Self {
            alias: "demo".into(),
            approved: false,
            scenario: Scenario::Normal,
            runner: None,
            panel: None,
            last_tick: None,
            run_alias: None,
            run_consent: None,
            texture: None,
            painted: None,
            next_tick: 0.0,
            last_draw: None,
        }
    }
}

fn scenario_name(s: Scenario) -> &'static str {
    match s {
        Scenario::Normal => "Обычный запуск",
        Scenario::Blocked => "Блокировка",
        Scenario::Unknown => "Незнакомый кадр",
        Scenario::Missing => "Нет кадра",
        Scenario::Delayed => "Кадр с задержкой",
        Scenario::Stalled => "Изменение не произошло",
        Scenario::BlockedAfterOpen => "Блокировка после шага",
    }
}

fn screen_name(screen: Screen) -> &'static str {
    match screen {
        Screen::Open => "OPEN · начало",
        Screen::Review => "REVIEW · проверка",
        Screen::Done => "DONE · готово",
        Screen::Blocked => "BLOCK · блокировка",
        Screen::Unknown => "Незнакомый экран",
    }
}

fn stage_name(stage: Stage) -> &'static str {
    match stage {
        Stage::Inspect => "Наблюдение",
        Stage::Open => "Проверка начального экрана",
        Stage::VerifyOpen => "Подтверждение открытия",
        Stage::Review => "Проверка списка",
        Stage::VerifyReview => "Подтверждение завершения",
    }
}

fn fail_name(failure: Failure) -> &'static str {
    match failure {
        Failure::ScopeMismatch => "Профиль или учебная панель изменились.",
        Failure::UnknownScreen => "Незнакомый экран. Действия остановлены.",
        Failure::Blocked => "Панель заблокирована. Действия остановлены.",
        Failure::ObservationTimeout => "Кадр не получен в пределах лимита.",
        Failure::VerificationTimeout => "Изменение не подтверждено. Повтора действия нет.",
        Failure::UnexpectedScreen { .. } => "Неожиданное состояние панели.",
        Failure::TickLimit => "Достигнут предел шагов.",
    }
}

impl RoutineUi {
    pub(super) fn status(&self) -> Option<Status> {
        self.runner.as_ref().map(Runner::status)
    }

    fn active(&self) -> bool {
        self.status().is_some_and(|s| !s.is_terminal())
    }

    fn running(&self) -> bool {
        matches!(self.status(), Some(Status::Running(_)))
    }

    pub(super) fn suspend(&mut self) {
        self.approved = false;
        if let Some(runner) = self.runner.as_mut() {
            runner.pause();
        }
    }

    fn launch(&mut self, consent: Consent, now: f64) {
        if self.active() || (consent == Consent::SyntheticActions && !self.approved) {
            return;
        }
        let Ok(profile) = Profile::new(self.alias.trim()) else {
            return;
        };
        let panel = SyntheticPanel::new(profile.clone(), self.scenario);
        let Ok(runner) = Runner::start(&panel, profile, consent, Limits::default()) else {
            return;
        };
        self.run_alias = Some(self.alias.trim().into());
        self.run_consent = Some(consent);
        self.panel = Some(panel);
        self.runner = Some(runner);
        self.approved = false; // fresh opt-in for each run
        self.last_tick = None;
        self.texture = None;
        self.painted = None;
        self.next_tick = now + TICK_SECONDS;
    }

    fn report_preview(&mut self, ui: &mut egui::Ui) {
        let Some(panel) = self.panel.as_ref() else {
            return;
        };
        let frame = panel.preview();
        let current = frame.screen();
        if self.texture.is_none() || self.painted != Some(current) {
            let image = egui::ColorImage::from_rgb(
                [lap_routines::WIDTH, lap_routines::HEIGHT],
                frame.rgb(),
            );
            if let Some(texture) = self.texture.as_mut() {
                texture.set(image, egui::TextureOptions::NEAREST);
            } else {
                self.texture = Some(ui.ctx().load_texture(
                    "lap-local-training-panel",
                    image,
                    egui::TextureOptions::NEAREST,
                ));
            }
            self.painted = Some(current);
        }
        if let Some(texture) = self.texture.as_ref() {
            let ratio = lap_routines::HEIGHT as f32 / lap_routines::WIDTH as f32;
            let scale = (ui.available_width() / lap_routines::WIDTH as f32)
                .floor()
                .clamp(1.0, 5.0);
            let width = lap_routines::WIDTH as f32 * scale;
            ui.vertical_centered(|ui| {
                ui.add(egui::Image::new((
                    texture.id(),
                    egui::vec2(width, width * ratio),
                )));
                design::muted(ui, "Учебный экран · 64 × 36 px");
            });
        }
        if let Some(tick) = self.last_tick {
            design::state_line(ui, "Проверок", &tick.ticks.to_string(), design::TEXT);
            let seen = tick
                .observation
                .map(screen_name)
                .unwrap_or("Кадр отсутствует");
            ui.label(
                egui::RichText::new(format!("Распознано: {seen}"))
                    .size(12.5)
                    .color(design::MUTED),
            );
        }
        let actions = if self.run_consent == Some(Consent::ObserveOnly) {
            panel.action_count().to_string()
        } else {
            format!("{} / 2", panel.action_count())
        };
        design::state_line(ui, "Действий", &actions, design::VIOLET);
    }

    fn report_status(&self, ui: &mut egui::Ui) {
        match self.status() {
            Some(Status::Running(stage)) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(egui::RichText::new(stage_name(stage)).color(design::ACCENT));
                });
            }
            Some(Status::Paused(_)) => design::badge(ui, "На паузе · без действий", design::WARN),
            Some(Status::Completed) => {
                design::badge(ui, "Сценарий успешно завершён", design::VIOLET)
            }
            Some(Status::Observed(screen)) => {
                design::badge(ui, "Наблюдение завершено", design::VIOLET);
                design::muted(ui, screen_name(screen));
            }
            Some(Status::Cancelled) => design::badge(ui, "Сценарий отменён", design::WARN),
            Some(Status::Failed(failure)) => {
                ui.label(egui::RichText::new(fail_name(failure)).color(design::ERROR));
            }
            None => {}
        }
    }

    pub(super) fn draw(&mut self, ui: &mut egui::Ui) {
        let now = ui.input(|i| i.time);
        let pass = ui.ctx().cumulative_pass_nr();
        let visible = ui.input(|i| i.viewport().minimized != Some(true));
        if !visible
            || self.last_draw.is_some_and(|(previous, time)| {
                pass > previous.saturating_add(1) || now - time > DRAW_GAP
            })
        {
            self.suspend();
        }
        self.last_draw = Some((pass, now));

        design::card(ui, |ui| {
            design::title(ui, Icon::Shield, "Лаборатория · офлайн");
            design::muted(ui, "Автоматизация собственной учебной панели LAP. Не управляет Android, игрой или Telegram.");
            if self.active() {
                design::muted(ui, format!("Учебный профиль: {}", self.alias.trim()));
                let paused = matches!(self.status(), Some(Status::Paused(_)));
                if design::action(
                    ui,
                    if paused {
                        "Продолжить сценарий"
                    } else {
                        "Пауза"
                    },
                    if paused { Icon::Play } else { Icon::Stop },
                    false,
                    visible,
                )
                .clicked()
                {
                    if paused {
                        if let Some(runner) = self.runner.as_mut() {
                            runner.resume();
                        }
                        self.next_tick = now + TICK_SECONDS;
                    } else {
                        self.suspend();
                    }
                }
                if design::action(ui, "Отменить сценарий", Icon::Close, false, true).clicked()
                {
                    if let Some(runner) = self.runner.as_mut() {
                        runner.cancel();
                    }
                }
            } else {
                design::muted(ui, "Учебный профиль (отдельно от плана)");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.alias)
                            .char_limit(24)
                            .desired_width(ui.available_width()),
                    )
                    .changed()
                {
                    self.approved = false;
                }
                ui.collapsing("Тестовые сценарии", |ui| {
                    let before = self.scenario;
                    egui::ComboBox::from_id_salt("training-scenario")
                        .width(ui.available_width())
                        .height(340.0)
                        .selected_text(scenario_name(self.scenario))
                        .show_ui(ui, |ui| {
                            for value in [
                                Scenario::Normal,
                                Scenario::Blocked,
                                Scenario::Unknown,
                                Scenario::Missing,
                                Scenario::Delayed,
                                Scenario::Stalled,
                                Scenario::BlockedAfterOpen,
                            ] {
                                ui.selectable_value(
                                    &mut self.scenario,
                                    value,
                                    scenario_name(value),
                                );
                            }
                        });
                    if self.scenario != before {
                        self.approved = false;
                    }
                });
                let valid = Profile::new(self.alias.trim()).is_ok();
                if !valid {
                    design::muted(ui, "1–24 латинских буквы, цифры, _ или -.");
                }
                ui.checkbox(&mut self.approved, "Разрешаю действия в учебной панели");
                if design::action(
                    ui,
                    "Запустить сценарий",
                    Icon::Play,
                    true,
                    valid && self.approved && visible,
                )
                .clicked()
                {
                    self.launch(Consent::SyntheticActions, now);
                }
                if design::action(ui, "Только наблюдение", Icon::Eye, false, valid && visible)
                    .clicked()
                {
                    self.launch(Consent::ObserveOnly, now);
                }
            }

            // Handle controls first. A click on Pause or Cancel at a scheduled
            // tick prevents that tick. Never catch up ticks after a UI stall.
            if visible && self.running() && now >= self.next_tick {
                if let (Some(runner), Some(panel)) = (self.runner.as_mut(), self.panel.as_mut()) {
                    self.last_tick = Some(runner.tick(panel));
                    self.next_tick = now + TICK_SECONDS;
                }
            }
            if self.running() {
                ui.ctx().request_repaint_after(Duration::from_secs_f64(
                    (self.next_tick - now).max(0.01),
                ));
            }
            if self.status().is_some_and(Status::is_terminal) {
                if let Some(alias) = self.run_alias.as_ref() {
                    design::muted(ui, format!("Результат · профиль {alias}"));
                }
            }
            self.report_status(ui);
            self.report_preview(ui);
            design::muted(ui,"До 16 проверок, не более двух действий. Выход из лаборатории приостанавливает сценарий.");
        });
    }

    #[cfg(test)]
    pub(super) fn actions(&self) -> u64 {
        self.panel
            .as_ref()
            .map(SyntheticPanel::action_count)
            .unwrap_or(0)
    }
}
