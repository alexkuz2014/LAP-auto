//! The single ordinary start path. This is presentation only: it invokes the
//! existing guarded setup/launch/privacy commands and never infers Google login
//! or guest/game readiness from process liveness.
use super::*;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Step { Check, Checking, Install, Installing, Recheck, SignIn, CloseLogin, LoginEnded, Retry, Busy, Unconfirmed, Ready, Group }
impl LapApp {
    fn current_step(&self)->Step {
        if self.multi.blocks_single(){return Step::Group;}
        if self.setup==SetupState::Installing{return Step::Installing;}
        if self.setup==SetupState::Checking{return Step::Checking;}
        if self.busy || self.privacy.mode()==TRANSITION{return Step::Busy;}
        if let Some(r)=&self.runtime {
            if !r.settings.headless{return Step::CloseLogin;}
            if !r.ready || self.incident==Incident::StopUnconfirmed{return Step::Unconfirmed;}
            return Step::Ready;
        }
        match self.setup{
            SetupState::Unknown=>Step::Check,
            SetupState::NeedInstall=>Step::Install,
            SetupState::Failed=>Step::Recheck,
            // Nonzero is an observed launcher failure, not evidence that
            // the user signed in and intentionally closed the Android window.
            SetupState::Ready if self.incident==Incident::VisibleSessionEnded
                && matches!(self.detail, Some(Detail(DevEvent::VisibleStatus, _, Some(code))) if code != 0)=>Step::Retry,
            SetupState::Ready if self.incident==Incident::VisibleSessionEnded=>Step::LoginEnded,
            SetupState::Ready if self.incident!=Incident::NoIncident && self.last_launch_headless.is_some()=>Step::Retry,
            SetupState::Ready if self.last_launch_headless==Some(true)=>Step::Retry,
            SetupState::Ready=>Step::SignIn,
            SetupState::Checking=>Step::Checking,
            SetupState::Installing=>Step::Installing,
        }
    }
    pub(super) fn simple_home(&mut self,ui:&mut egui::Ui){
        let step=self.current_step();
        let heading=match step{
            Step::Ready=>"Управление Android",
            Step::Group=>"Ваши Android-сеансы",
            Step::CloseLogin|Step::LoginEnded=>"Вход в Google",
            Step::Retry if self.incident==Incident::VisibleSessionEnded || self.last_launch_headless==Some(false)=>"Вход в Google",
            _=>"Начните с Android",
        };
        let recovering=self.incident!=Incident::NoIncident && step!=Step::LoginEnded;
        design::section(ui,heading,if recovering{"Восстановление на этом экране."}else if matches!(step,Step::Ready|Step::Group){"Управление локальными сеансами."}else{"Один следующий шаг. Telegram можно подключить позже."});
        design::card(ui,|ui| {
            let normal=!self.busy && !self.multi.blocks_single() && self.runtime.is_none() && self.bot_state==BotState::Stopped && self.privacy.mode()==IDLE;
            match step {
                Step::Check=>{
                    ui.heading("Подготовка Android");
                    design::muted(ui,"Проверим компьютер и уже установленные компоненты. Если чего-то не хватает, предложим загрузить их здесь.");
                    if design::action(ui,"Настроить Android",Icon::Download,true,normal).clicked(){self.detect_setup();}
                }
                Step::Checking=>{
                    ui.horizontal(|ui|{ui.spinner();ui.strong("Проверяем компьютер…");});
                    design::muted(ui,&self.setup_message);
                }
                Step::Install=>{
                    ui.heading("Подготовьте Android");
                    design::muted(ui,&self.setup_message);
                    design::muted(ui,"LAP загрузит недостающие официальные компоненты. Ваши существующие AVD не нужно удалять.");
                    ui.hyperlink_to("Условия лицензии Android SDK","https://developer.android.com/studio/#command-tools");
                    if !self.java_found{
                        design::muted(ui,"Если Java 17+ отсутствует, потребуется локальная загрузка официального Corretto OpenJDK (~200 МБ).");
                        ui.hyperlink_to("Об официальном Corretto","https://aws.amazon.com/corretto/");
                    }
                    ui.add_enabled_ui(normal,|ui|{ui.checkbox(&mut self.license_review,"Принимаю условия SDK и разрешаю загрузку. Дополнительные лицензии подтвержу в официальной консоли.");});
                    if design::action(ui,"Подготовить Android",Icon::Download,true,normal&&self.license_review).clicked(){self.start_provision();}
                    if ui.link("Проверить ещё раз").clicked()&&normal{self.detect_setup();}
                }
                Step::Installing=>{
                    ui.horizontal(|ui|{ui.spinner();ui.strong("Подготавливаем Android…");});
                    if !self.setup_stage.is_empty(){ui.label(egui::RichText::new(&self.setup_stage).color(design::ACCENT));}
                    design::muted(ui,&self.setup_message);
                    if design::action(ui,"Отменить установку",Icon::Close,false,self.provision_stop.as_ref().is_some_and(|s|!s.load(Ordering::Acquire))).clicked(){self.cancel_provision();}
                }
                Step::Recheck=>{
                    ui.heading("Подготовка не завершена");
                    design::muted(ui,&self.setup_message);
                    if design::action(ui,"Повторить проверку",Icon::Refresh,true,normal).clicked(){self.detect_setup();}
                }
                Step::SignIn=>{
                    ui.heading("Android подготовлен");
                    design::muted(ui,"Кнопка откроет окно Android. В нём откройте Play Маркет и нажмите «Войти». LAP не получает ваш пароль.");
                    if !self.keyboard_repair_ui(ui) && design::action(ui,"Войти в Google",Icon::Play,true,normal&&self.launch_settings(false).is_some()).clicked(){self.request_launch(false);}
                    if ui.link("Уже вошли? Запустить в фоне").clicked()&&normal&&self.launch_settings(true).is_some(){self.request_launch(true);}
                }
                Step::CloseLogin=>{
                    if self.runtime.as_ref().is_some_and(|r| r.ready) {
                        ui.heading("Войдите в официальном окне");
                        login_ui::input_help(ui);
                        design::muted(ui,"Запущенный процесс ещё не подтверждает вход. После завершения закройте только Android обычным способом.");
                    } else {
                        ui.heading("Состояние окна не подтверждено");
                        design::muted(ui,"Закройте окно Android обычным способом, если оно ещё открыто. Новый сеанс не запустится до подтверждения остановки.");
                    }
                    if design::action(ui,LOGIN_DONE,Icon::Check,true,!self.busy).clicked(){self.request_launch(true);}
                    ui.horizontal_wrapped(|ui|{
                        if ui.link("Проверить состояние Android").clicked(){self.post(Work::VisibleStatus(self.privacy.epoch()));}
                        if ui.link("Остановить Android").clicked(){self.transition(Pending::Stop);}
                    });
                }
                Step::LoginEnded=>{
                    ui.heading("Окно Android закрылось");
                    design::muted(ui,"Если вы сами завершили вход, запустите Android в фоне. Если окно исчезло само — повторите вход. Вход не проверен приложением.");
                    if design::action(ui,"Запустить в фоне",Icon::Play,true,normal&&self.launch_settings(true).is_some()).clicked(){self.request_launch(true);}
                    if !self.keyboard_repair_ui(ui) && ui.link("Повторить вход в Google").clicked()&&normal&&self.launch_settings(false).is_some(){self.request_launch(false);}
                }
                Step::Retry=>{
                    let headless=self.incident!=Incident::VisibleSessionEnded && self.last_launch_headless.unwrap_or(false);
                    ui.heading(if self.incident==Incident::VisibleSessionEnded{"Окно Android закрылось"}else if self.incident==Incident::NoIncident{"Android остановлен"}else{"Не удалось запустить Android"});
                    if self.incident==Incident::NoIncident { design::muted(ui,"Можно снова открыть существующий Android."); }
                    else { ui.label(egui::RichText::new(&self.status).color(design::WARN).size(12.5)); }
                    if (headless || !self.keyboard_repair_ui(ui)) && design::action(ui,if headless{"Запустить Android снова"}else{"Повторить вход в Google"},Icon::Refresh,true,normal&&self.launch_settings(headless).is_some()).clicked(){self.request_launch(headless);}
                    if headless && ui.link("Открыть видимый Android для входа").clicked()&&normal&&self.launch_settings(false).is_some(){self.request_launch(false);}
                }
                Step::Busy=>{
                    ui.horizontal(|ui|{ui.spinner();ui.strong("Выполняется запрос…");});
                    if self.launch_cancel.as_ref().is_some_and(|cancel|!cancel.load(Ordering::Acquire)){
                        if design::action(ui,"Отменить запуск",Icon::Close,false,true).clicked(){self.request_stop_all();}
                    }
                }
                Step::Unconfirmed=>{
                    ui.heading("Состояние не подтверждено");
                    design::muted(ui,"Не считаем Android готовым к работе. Проверьте состояние или остановите сеанс перед новым запуском.");
                    if design::action(ui,"Проверить состояние Android",Icon::Refresh,true,!self.busy).clicked(){self.post(Work::Status(self.privacy.epoch()));}
                    if ui.link("Остановить Android").clicked(){self.transition(Pending::Stop);}
                }
                Step::Ready=>{
                    ui.heading("Android · фоновое управление");
                    if !self.avd_name.trim().is_empty(){design::muted(ui,format!("Профиль Android: {}",self.avd_name));}
                    design::muted(ui,"При запуске проверен защищённый локальный канал, а не загрузка Android или вход в игру.");
                    if self.bot_state==BotState::Running {design::muted(ui,"Локальный экран сначала остановит Telegram.");}
                    if design::action(ui,"Открыть игровой экран",Icon::Eye,true,!self.busy).clicked(){
                        self.multi_view=false;self.switch_tab(Tab::Device);
                        if self.privacy.mode()!=PREVIEW && !self.busy{self.transition(Pending::Preview);}
                    }
                    ui.horizontal_wrapped(|ui|{
                        if ui.link("Проверить состояние Android").clicked(){self.post(Work::Status(self.privacy.epoch()));}
                        if ui.link("Остановить Android").clicked(){self.transition(Pending::Stop);}
                        if ui.link("Войти в Google").clicked(){self.request_launch(false);}
                    });
                    let mut keep=self.background.keep_running;
                    if ui.checkbox(&mut keep,"Оставить LAP работающим при закрытии окна").changed(){self.set_keep_running(keep,ui.ctx());}
                    design::muted(ui,"По умолчанию закрытие завершает LAP. Фоновый режим не означает автоматическую игру.");
                }
                Step::Group=>{
                    ui.heading("Открыта группа Android");
                    design::muted(ui,"Управляйте отдельными сеансами и их доступом в списке устройств.");
                    if design::action(ui,"Открыть список аккаунтов",Icon::Device,true,true).clicked(){self.multi_view=true;self.switch_tab(Tab::Device);}
                }
            }
            if matches!(step, Step::SignIn | Step::CloseLogin | Step::LoginEnded | Step::Retry) {
                self.login_trouble(ui,step==Step::CloseLogin);
            } else {
                self.host_budget.hide();
            }
            if matches!(step, Step::SignIn | Step::CloseLogin | Step::LoginEnded | Step::Ready) {
                login_ui::game_access_help(ui);
            }
            // Reasons remain on the same screen as the next safe action. The
            // summary uses a closed diagnostic schema and contains no raw logs.
            let clean_close=step==Step::LoginEnded && matches!(self.detail,Some(Detail(DevEvent::VisibleStatus,_,Some(0))));
            if self.incident!=Incident::NoIncident && !clean_close {
                ui.separator();
                if step!=Step::Retry {
                    ui.label(egui::RichText::new("Сведения о сеансе").strong());
                    if self.status!=INITIAL_HINT && (self.status!=self.setup_message || step==Step::Unconfirmed) {ui.label(egui::RichText::new(&self.status).color(design::WARN).size(12.5));}
                }
                if ui.button("Копировать код сбоя").clicked(){ui.ctx().copy_text(self.incident.summary(self.detail));self.support_feedback=support_ui::Feedback::SummaryCopied;}
                if self.support_feedback==support_ui::Feedback::SummaryCopied{design::muted(ui,"Безопасный код сбоя скопирован.");}
                design::muted(ui,"Журналы: Настройки, раздел «Дополнительные инструменты».");
            }else if !clean_close && self.status!=INITIAL_HINT && !matches!(step,Step::Checking|Step::Installing|Step::Recheck){
                design::muted(ui,&self.status);
            }
        });
        // Telegram remains in Settings, but is not a second setup task
        // while the user is trying to recover the Android process.
        if self.tab==Tab::Overview && ui.link("Разобрать игровой экран").clicked(){self.open_home_inspection();}
        if recovering { return; }
        design::card(ui,|ui|{
            design::title(ui,Icon::Bot,"Telegram");
            let (telegram,ink)=self.telegram_state();design::badge(ui,telegram,ink);
            design::muted(ui,"Необязательно. План доступен отдельно, без Android.");
            if !self.multi.blocks_single()&&self.bot_state==BotState::Stopped&&self.privacy.mode()==IDLE&&!self.busy {
                if ui.link("Подключить Telegram").clicked(){self.telegram_open=true;self.switch_tab(Tab::Settings);}
            }
        });
    }
}
