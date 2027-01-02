//! Settings for the next visible Android window. This module never receives
//! guest input or handles a device, process, clipboard, or Google credential.
use super::{design, egui, DevClass, Icon, VisibleGraphics, VisibleGraphicsObservation};

fn graphics_label(mode: VisibleGraphics) -> &'static str {
    match mode {
        VisibleGraphics::Auto => "Авто (рекомендуется)",
        VisibleGraphics::Host => "Видеокарта компьютера",
        VisibleGraphics::Software => "Программная графика",
    }
}

pub(super) fn requested_class(mode: VisibleGraphics) -> DevClass {
    match mode {
        VisibleGraphics::Auto => DevClass::AutoGraphics,
        VisibleGraphics::Host => DevClass::HostGraphics,
        VisibleGraphics::Software => DevClass::SoftwareGraphics,
    }
}

pub(super) fn graphics_settings(ui: &mut egui::Ui, next: &mut VisibleGraphics) {
    design::card(ui, |ui| {
        design::title(ui, Icon::Device, "Графика окна Android");
        egui::ComboBox::from_id_salt("visible-android-graphics")
            .selected_text(graphics_label(*next))
            .show_ui(ui, |ui| {
                for mode in [VisibleGraphics::Auto, VisibleGraphics::Host, VisibleGraphics::Software] {
                    ui.selectable_value(next, mode, graphics_label(mode));
                }
            });
        design::muted(ui, match next {
            VisibleGraphics::Auto => "Эмулятор сам выберет режим и может использовать программную графику.",
            VisibleGraphics::Host => "Запрос графики компьютера, не гарантия ускорения. При чёрном экране попробуйте совместимость.",
            VisibleGraphics::Software => "Для проблем с видеодрайвером. Этот режим может работать медленнее.",
        });
        design::muted(ui, "Только для следующего открытия окна. Текущий вход не прервётся. После перезапуска LAP снова выберет «Авто».");
    });
}

const INPUT_TIP: &str = "В Play Маркете нажмите «Войти». Щёлкните в поле ввода внутри окна Android и печатайте там, не в LAP.";
const IME_TIP: &str = "Попробуйте клавиши на экране Android. Если их нет: в настройках Android откройте «Система → Клавиатура → Физическая клавиатура» и включите экранную клавиатуру, если такой пункт есть.";
pub(super) fn input_help(ui: &mut egui::Ui) {
    design::muted(ui, INPUT_TIP);
}

pub(super) fn game_access_help(ui: &mut egui::Ui) {
    ui.collapsing("Игра сообщает об ошибке [1051]?", |ui| {
        design::muted(ui, "Если игра просит создать персонажа в мобильном приложении, это ограничение самой игры. Откройте официальную игру на телефоне.");
        design::muted(ui, "Проверьте персонажа и привязку к нужному аккаунту. Для нового аккаунта создайте первого персонажа по подсказке в игре. Не отвязывайте и не удаляйте существующего персонажа.");
        design::muted(ui, "Если ошибка остаётся, обратитесь в игровую поддержку. Смена графики, сброс Android и новый пароль её не исправляют.");
    });
}


use super::{LapApp, Privacy, ProvisionedRuntime, SetupState, Work, BotState, IDLE};
use lap_provision::{enable_managed_keyboard, managed_keyboard_state, ManagedKeyboardState};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum KeyboardWork { Inspect, Enable }

#[derive(Default)]
pub(super) struct KeyboardUi {
    needs_enable: Option<ProvisionedRuntime>,
    uncertain: bool,
    pending_enable: Option<(u64, ProvisionedRuntime, VisibleGraphics)>,
}

impl KeyboardUi {
    pub(super) fn select(&mut self, target: &ProvisionedRuntime, state: ManagedKeyboardState) {
        // Preserve only a previously identified target after an inconclusive
        // repair. No second write or launch without another explicit click.
        if state == ManagedKeyboardState::Unavailable && self.uncertain
            && self.needs_enable.as_ref() == Some(target) { return; }
        self.needs_enable = (state == ManagedKeyboardState::NeedsEnable).then(|| target.clone());
        self.uncertain = false;
    }
}

pub(super) fn keyboard_work(privacy: &Privacy, epoch: u64, stopped: bool, target: &ProvisionedRuntime, op: KeyboardWork) -> ManagedKeyboardState {
    use ManagedKeyboardState::*;
    let Ok(_guard) = privacy.gate.lock() else { return Unavailable };
    if !stopped || privacy.mode() != IDLE || privacy.epoch() != epoch { return Unavailable; }
    match (managed_keyboard_state(target), op) {
        (NeedsEnable, KeyboardWork::Enable) => {
            if enable_managed_keyboard(target).is_ok() { managed_keyboard_state(target) }
            else { Unavailable }
        }
        (state, _) => state,
    }
}

impl LapApp {
    fn is_selected_keyboard_target(&self, target: &ProvisionedRuntime) -> bool {
        self.setup == SetupState::Ready && self.avd_root.is_some()
            && self.avd_root == target.avd_root
            && self.avd_name == target.avd_name
            && std::path::Path::new(self.emulator_path.trim()) == target.emulator_path
    }
    pub(super) fn receive_keyboard(&mut self, epoch: u64, target: ProvisionedRuntime, op: KeyboardWork, state: ManagedKeyboardState) {
        let requested = self.keyboard.pending_enable.as_ref()
            .filter(|(e, t, _)| *e == epoch && *t == target)
            .map(|(_, _, mode)| *mode);
        if op == KeyboardWork::Enable {
            if requested.is_none() { return; }
            self.keyboard.pending_enable = None;
            self.busy = false;
        }
        if self.privacy.mode() != IDLE || self.privacy.epoch() != epoch || !self.is_selected_keyboard_target(&target) { return; }
        if op == KeyboardWork::Enable && state == ManagedKeyboardState::Unavailable {
            self.keyboard.needs_enable = Some(target.clone());
            self.keyboard.uncertain = true;
        } else {
            self.keyboard.select(&target,state);
        }
        if let (KeyboardWork::Enable, Some(mode)) = (op, requested) {
            if state == ManagedKeyboardState::Enabled && self.can_start_login() {
                self.open_login_once(mode);
            } else if state != ManagedKeyboardState::Enabled {
                self.status = "Не удалось подтвердить, что клавиатура включена. Окно входа не запущено.".into();
            }
        }
    }

    fn can_start_login(&self) -> bool {
        !self.busy && !self.stop_requested && !self.background.exiting && self.runtime.is_none()
            && self.privacy.mode() == IDLE && self.bot_state == BotState::Stopped && !self.multi.blocks_single()
            && self.launch_settings(false).is_some()
    }
    fn repair_target(&self) -> Option<ProvisionedRuntime> {
        self.keyboard.needs_enable.as_ref().filter(|t| self.is_selected_keyboard_target(t)).cloned()
    }
    // A one-shot option is captured with this launch only. It never rewrites an AVD
    // renderer, changes the ordinary preference, or stops an active login.
    fn open_login_once(&mut self, mode: VisibleGraphics) {
        if !self.can_start_login() { return; }
        let Some(mut settings) = self.launch_settings(false) else { return; };
        settings.visible_graphics = mode;
        self.last_launch_headless = Some(false);
        self.transition(super::Pending::Configure(settings));
    }
    fn enable_and_open(&mut self, target: ProvisionedRuntime, mode: VisibleGraphics) {
        if !self.can_start_login() || !self.is_selected_keyboard_target(&target) { return; }
        let epoch = self.privacy.epoch();
        self.busy = true;
        self.keyboard.pending_enable = Some((epoch, target.clone(), mode));
        if !self.post(Work::Keyboard(epoch, target, KeyboardWork::Enable)) {
            self.keyboard.pending_enable = None;
        }
    }
    /// Returns true if this replaces the ordinary primary sign-in button.
    pub(super) fn keyboard_repair_ui(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(target) = self.repair_target() else { return false; };
        if !self.can_start_login() { return false; }
        let label = if self.keyboard.uncertain {
            design::muted(ui, "Не удалось проверить результат. Если профиль открыт в другом окне Android, закройте его обычным способом. Повторная проверка включит клавиатуру, только если она выключена.");
            "Проверить клавиатуру и войти"
        } else {
            design::muted(ui, "В профиле LAP выключена клавиатура ПК. Кнопка включит её для этого профиля и откроет тот же Android.");
            "Включить клавиатуру и войти"
        };
        if design::action(ui,label,Icon::Play,true,true).clicked() {
            self.enable_and_open(target,self.next_visible_graphics);
        }
        if ui.link("Открыть без изменений").clicked() { self.open_login_once(self.next_visible_graphics); }
        true
    }
    pub(super) fn login_trouble(&mut self, ui: &mut egui::Ui, active: bool) {
        let software = self.observed_graphics == VisibleGraphicsObservation::SoftwareAdapterReported;
        if software {
            ui.label(egui::RichText::new(if active {"SDK сообщает о программной графике"} else {"Прошлый запуск: программная графика"}).color(design::WARN).size(12.5));
        }
        // Keep the main screen uncluttered; explicit troubleshooting does not
        // change the active renderer, inspect Google credentials or restart.
        let panel = ui.collapsing("Окно тормозит или не печатает?", |ui| {
            if let Some(runtime) = self.runtime.as_ref().filter(|r| !r.settings.headless) {
                design::muted(ui, format!("Запрошено: {}", graphics_label(runtime.settings.visible_graphics)));
            }
            if software {
                design::muted(ui, "Это отчёт эмулятора об адаптере, а не замер скорости. Даже запрос видеокарты не гарантирует выбор дискретного GPU.");
            } else {
                design::muted(ui, "Фактическая графика пока не определена. Режим «Авто» или «Видеокарта» сам по себе не подтверждает ускорение.");
            }
            if active {
                design::muted(ui, IME_TIP);
                design::muted(ui, "Если тормозит весь Android, закройте только его окно обычным способом. Здесь можно будет открыть его с видеокартой. Если медлит только страница Google, проблема может быть не в графике.");
                self.host_budget.draw(ui);
                return;
            }
            if !self.can_start_login() { self.host_budget.hide(); return; }
            let target = self.repair_target();
            let label = if target.is_some() {
                design::muted(ui, "Проверит клавиатуру ПК и включит её, если она выключена. Запросит видеокарту только для этого запуска.");
                "Войти с клавиатурой и видеокартой"
            } else {
                design::muted(ui, "На один запуск попросим эмулятор использовать видеокарту вместо автоматического выбора. Настройки профиля не изменятся.");
                "Открыть с видеокартой"
            };
            if design::action(ui,label,Icon::Play,false,true).clicked() {
                if let Some(target)=target.clone() {self.enable_and_open(target,VisibleGraphics::Host);}
                else {self.open_login_once(VisibleGraphics::Host);}
            }
            design::muted(ui, "При чёрном экране, артефактах или закрытии окна попробуйте совместимость. Она может работать медленнее.");
            if design::action(ui,if target.is_some(){"Клавиатура и совместимость"}else{"Открыть в режиме совместимости"},Icon::Play,false,self.can_start_login()).clicked() {
                if let Some(target)=target {self.enable_and_open(target,VisibleGraphics::Software);}
                else {self.open_login_once(VisibleGraphics::Software);}
            }
            if self.can_start_login() { self.host_budget.draw(ui); }
        });
        if panel.body_returned.is_none() || panel.header_response.clicked() { self.host_budget.hide(); }
    }
}
