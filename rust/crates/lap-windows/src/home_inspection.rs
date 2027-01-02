//! Read-only Home inspector. A chosen file never consults an emulator. A live
//! read is pinned to one existing owned runtime and cannot authorize input.
use super::*;

pub(super) const READ_HINT: u8 = 5;
#[derive(Default)]
pub(super) struct HomeInspector {
    pub open: bool,
    current: bool,
    bound: Option<Arc<ManagedEmulator>>,
}

/// The private read gate is deliberately distinct from PREVIEW: no manual or
/// Telegram input command is accepted in this mode. Pixels stay in this worker.
pub(super) fn read_hint(
    runtime: Option<&RuntimeInfo>, target: &Arc<ManagedEmulator>, privacy: &Privacy,
    epoch: u64, lang: GameLanguage, focus: lap_field_guide::Focus,
) -> field_ui::Answer {
    let allowed = || privacy.mode()==READ_HINT && privacy.epoch()==epoch;
    if !allowed(){return Err("Разбор закрыт.");}
    let px = {
        let _lock=privacy.gate.lock().map_err(|_|"Локальный канал недоступен.")?;
        let rt=runtime.filter(|r| r.ready && r.settings.headless && Arc::ptr_eq(&r.control,target) && allowed())
            .ok_or("Выбранный Android больше не доступен.")?;
        let shot=rt.control.screenshot().map_err(|_|"Не удалось получить игровой кадр. Можно открыть PNG.")?;
        if !allowed(){return Err("Разбор закрыт.");}
        PreviewPixels::decode(shot).map_err(|_|"Не удалось прочитать игровой кадр.")?
    };
    if !allowed(){return Err("Разбор закрыт.");}
    let provider=lap_field_guide::reader::default_provider(lang)?;
    lap_field_guide::reader::read_focused_while(px.width,px.height,&px.rgba,&provider,focus,allowed)
}

impl LapApp {
    fn inspect_target(&self) -> Option<&RuntimeInfo> {
        if self.busy || self.bot_state!=BotState::Stopped || self.pairing_stop.is_some()
            || self.multi.blocks_single() || self.incident==Incident::StopUnconfirmed
            || !matches!(self.privacy.mode(), IDLE | READ_HINT) { return None; }
        self.runtime.as_ref().filter(|r|r.ready && r.settings.headless && !r.settings.avd.is_empty() && r.settings.avd==self.avd_name)
    }
    pub(super) fn open_home_inspection(&mut self){
        self.guide.reset();
        let bound=self.inspect_target().map(|r|r.control.clone());
        self.home_inspector=HomeInspector{open:true,current:bound.is_some(),bound};
    }
    pub(super) fn close_home_inspection(&mut self){
        if !self.home_inspector.open{return;}
        if self.privacy.mode()==READ_HINT{self.privacy.set(IDLE);}
        self.guide.reset();self.home_inspector=Default::default();
    }
    fn bound_home_target(&self)->Option<&RuntimeInfo>{
        let owner=self.home_inspector.bound.as_ref()?;
        self.inspect_target().filter(|r|Arc::ptr_eq(&r.control,owner))
    }
    pub(super) fn receive_home_hint(&mut self,epoch:u64,answer:field_ui::Answer){
        if self.privacy.mode()!=READ_HINT || self.privacy.epoch()!=epoch{return;}
        let valid=self.tab==Tab::Overview && self.home_inspector.open && self.home_inspector.current && self.bound_home_target().is_some();
        self.privacy.set(IDLE);
        if valid{self.guide.result=Some(answer);}
    }
    fn home_hint(&mut self){
        if self.tab!=Tab::Overview || !self.home_inspector.open || !self.home_inspector.current || self.privacy.mode()!=IDLE{return;}
        let Some(target)=self.bound_home_target().map(|r|r.control.clone()) else{return;};
        self.guide.result=None;
        let epoch=self.privacy.set(READ_HINT);
        if !self.post(Work::ReadHint(epoch,target,self.guide.lang,self.guide.focus)){
            self.guide.result=Some(Err("Не удалось начать локальный разбор."));
        }
    }
    pub(super) fn home_inspection_view(&mut self,ui:&mut egui::Ui){
        if ui.link("Назад на главную").clicked(){self.close_home_inspection();return;}
        design::section(ui,"Разбор игры","Задание или подсказка на одном кадре. LAP ничего не нажимает.");
        let target=self.inspect_target().map(|r|r.settings.avd.clone());
        if self.home_inspector.current && self.bound_home_target().is_none(){
            if self.privacy.mode()==READ_HINT{self.privacy.set(IDLE);}
            self.guide.reset();self.home_inspector.current=false;self.home_inspector.bound=None;
        }
        design::card(ui,|ui|{
            let wait=self.privacy.mode()==READ_HINT;
            if let Some(avd)=target{
                let before=self.home_inspector.current;
                ui.horizontal_wrapped(|ui|{
                    ui.selectable_value(&mut self.home_inspector.current,true,"Текущий Android");
                    ui.selectable_value(&mut self.home_inspector.current,false,"Файл PNG");
                });
                if before!=self.home_inspector.current{
                    if wait {self.privacy.set(IDLE);}
                    self.guide.reset();
                    self.home_inspector.bound=if self.home_inspector.current {self.inspect_target().map(|r|r.control.clone())}else{None};
                }
                if self.home_inspector.current{design::muted(ui,format!("Только выбранный профиль: {avd}"));}
            }else{
                design::muted(ui,if self.multi.blocks_single(){"Здесь можно открыть PNG. Для кадра отдельного профиля откройте его приватный просмотр в разделе «Игра»."}else{"Откройте игровой PNG с компьютера. Вход, Android и Telegram не требуются."});
            }
            let live=self.home_inspector.current;
            if self.guide.home_sources(ui,live,self.privacy.mode()==READ_HINT){self.home_hint();}
        });
    }
}
