//! Local-only consent surface for exactly one profile and one identity.
//! No Telegram discovery, allowlist membership or new session creates a link.
use crate::design::{self, Icon};
use eframe::egui;
use lap_link::LocalProfileLink;
use lap_local::LocalSaas;
use std::{collections::BTreeSet,sync::Arc};

#[derive(Default)]
pub struct LinkUi {
    router:Option<Arc<LocalProfileLink>>,
    live_ids:Option<BTreeSet<i64>>,
    selected_id:Option<i64>,
    selected_alias:Option<String>,
    consent:bool,
    message:String,
}
impl LinkUi {
    fn clear_selection(&mut self) {
        self.selected_id=None;self.selected_alias=None;self.consent=false;
    }
    /// A new dispatcher always gets a fresh, unlinked router. If local
    /// tools are unavailable, Telegram still works without this extension.
    pub fn begin(&mut self,local:Option<&LocalSaas>,ids:BTreeSet<i64>)->Option<Arc<LocalProfileLink>> {
        self.end(local);
        self.live_ids=Some(ids.clone());
        let router=local.and_then(|session|session.new_bot_link(ids).ok());
        self.router=router.clone();
        self.message=if router.is_some(){"Связь не создана. Выберите профиль и получателя вручную."}else{"Локальная связь недоступна. Данные не передаются."}.into();
        router
    }
    /// Revoke this route before stopping the dispatcher or entering local
    /// login/preview. Closed routers cannot be restored by a late UI action.
    pub fn end(&mut self,local:Option<&LocalSaas>){
        if let Some(router)=self.router.take(){let _=router.close_session();}
        if let Some(session)=local{let _=session.close_bot_link();}
        self.live_ids=None;self.clear_selection();self.message.clear();
    }
    pub fn allowlist_matches(&self,ids:Option<&BTreeSet<i64>>)->bool{
        self.live_ids.as_ref()==ids && self.live_ids.is_some()
    }
    fn confirm(&mut self,local:&LocalSaas)->bool {
        if !self.consent{return false;}
        // A consent checkbox is single-use, even on validation failure.
        self.consent=false;
        let (Some(router),Some(ids),Some(id),Some(alias))=(&self.router,&self.live_ids,self.selected_id,self.selected_alias.as_deref())else{return false;};
        if !ids.contains(&id)||!local.local_profile_aliases().is_ok_and(|aliases|aliases.iter().any(|a|a==alias)){
            self.message="Выбор изменился. Укажите существующий профиль и разрешённый ID заново.".into();return false;
        }
        if router.link_profile(id,alias).is_ok(){
            self.message="Доступ к одному профилю разрешён до ручного отзыва или остановки бота.".into();self.clear_selection();true
        }else{
            self.message="Связь не создана. Проверьте текущий сеанс и повторите выбор.".into();false
        }
    }
    fn unlink(&mut self)->bool {
        self.clear_selection();
        match self.router.as_ref().map(|router|router.unlink()) {
            Some(Ok(_))=>{self.message="Доступ отозван. Уже доставленные сообщения Telegram не удалены.".into();true}
            _=>{self.message="Не удалось подтвердить отзыв. Остановите Telegram; маршрут будет закрыт.".into();false}
        }
    }
    pub fn draw(&mut self,ui:&mut egui::Ui,local:Option<&LocalSaas>,active:bool,local_busy:bool) {
        design::card(ui,|ui|{
            design::title(ui,Icon::Link,"Связать локальный профиль");
            design::muted(ui,"По умолчанию локальные профили отделены от Telegram. Связь не объединяет данные и не сохраняется между сеансами.");
            let (Some(local),Some(router))=(local,self.router.as_ref())else{
                design::badge(ui,"Не связан",design::MUTED);
                design::muted(ui,"Чтобы явно предоставить доступ, запустите настроенный Telegram-бот. Локальные инструменты доступны и без него.");return;
            };
            match router.linked_profile(){
                Ok(Some(mapping))=>{
                    design::badge(ui,"Один профиль связан",design::ACCENT);
                    design::muted(ui,"Локальный профиль");ui.label(egui::RichText::new(mapping.local_alias).strong().color(design::TEXT));
                    design::muted(ui,"Получатель · Telegram ID");ui.label(egui::RichText::new(mapping.telegram_owner_id.to_string()).monospace().color(design::ACCENT));
                    design::muted(ui,"Команды /linked_* читают и меняют только этот профиль. Другие профили, напоминания, ключи Tracker и настройки не передаются.");
                    if design::action(ui,"Немедленно отвязать",Icon::Close,true,true).clicked(){self.unlink();}
                }
                Ok(None)=>{
                    design::badge(ui,"Не связан",design::MUTED);
                    let aliases=local.local_profile_aliases().unwrap_or_default();
                    let ids=self.live_ids.as_ref().cloned().unwrap_or_default();
                    if self.selected_alias.as_ref().is_some_and(|alias|!aliases.contains(alias)){self.selected_alias=None;self.consent=false;}
                    if self.selected_id.is_some_and(|id|!ids.contains(&id)){self.selected_id=None;self.consent=false;}
                    ui.add_enabled_ui(active&&!local_busy,|ui|{
                        let (old_id,old_alias)=(self.selected_id,self.selected_alias.clone());
                        design::muted(ui,"Один существующий локальный профиль");
                        egui::ComboBox::from_id_salt("link-alias").width(ui.available_width())
                            .selected_text(self.selected_alias.as_deref().unwrap_or("Выберите профиль"))
                            .show_ui(ui,|ui|for alias in &aliases {ui.selectable_value(&mut self.selected_alias,Some(alias.clone()),alias);});
                        design::muted(ui,"Один ID из разрешённого списка текущего бота");
                        egui::ComboBox::from_id_salt("link-id").width(ui.available_width())
                            .selected_text(self.selected_id.map_or_else(||"Выберите Telegram ID".into(),|id|id.to_string()))
                            .show_ui(ui,|ui|for &id in &ids {ui.selectable_value(&mut self.selected_id,Some(id),id.to_string());});
                        if old_id!=self.selected_id||old_alias!=self.selected_alias{self.consent=false;}
                        if let (Some(alias),Some(id))=(&self.selected_alias,self.selected_id){
                            ui.label(egui::RichText::new(format!("Разрешить {id} доступ к {alias}")).strong().color(design::TEXT));
                            design::muted(ui,"По его явным командам задачи, описания, ручные ресурсы и журнал будут переданы через Telegram Bot API; он сможет изменять эти данные. Уведомления автоматически не отправляются. Отзыв не удалит уже доставленные сообщения.");
                            ui.checkbox(&mut self.consent,"Я разрешаю этот доступ выбранному ID");
                        }
                        if design::action(ui,"Подтвердить связь",Icon::Check,true,active&&self.consent&&self.selected_id.is_some()&&self.selected_alias.is_some()).clicked(){self.confirm(local);}
                    });
                }
                Err(_)=>{design::muted(ui,"Связь недоступна. Остановите Telegram для закрытия маршрута.");}
            }
            if !self.message.is_empty(){design::muted(ui,&self.message);}
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lap_local::{LocalAction,PlannerAction,Category};
    fn select(ui:&mut LinkUi,alias:&str,id:i64,consent:bool){ui.selected_alias=Some(alias.into());ui.selected_id=Some(id);ui.consent=consent;}
    #[test]
    fn explicit_one_profile_consent_only_and_revocation(){
        let local=LocalSaas::new(1).unwrap();
        local.execute_at(LocalAction::Planner(PlannerAction::SelectProfile{alias:"shared".into()}),10).unwrap();
        local.execute_at(LocalAction::Planner(PlannerAction::AddTask{category:Category::Construction,minutes:1,label:"shared label".into()}),10).unwrap();
        local.execute_at(LocalAction::Planner(PlannerAction::SelectProfile{alias:"private".into()}),10).unwrap();
        local.execute_at(LocalAction::Planner(PlannerAction::AddTask{category:Category::Construction,minutes:1,label:"private label".into()}),10).unwrap();
        let mut ui=LinkUi::default();let ids=BTreeSet::from([42,43]);
        let router=ui.begin(Some(&local),ids.clone()).unwrap();assert!(router.linked_profile().unwrap().is_none());
        assert!(ui.allowlist_matches(Some(&ids)));assert!(!ui.allowlist_matches(Some(&BTreeSet::from([43]))));
        select(&mut ui,"shared",42,false);assert!(!ui.confirm(&local));
        select(&mut ui,"shared",99,true);assert!(!ui.confirm(&local));assert!(router.linked_profile().unwrap().is_none());
        select(&mut ui,"unknown",42,true);assert!(!ui.confirm(&local));
        select(&mut ui,"shared",42,true);assert!(ui.confirm(&local));assert!(!ui.consent);
        let answer=router.handle_at(42,"/linked_tasks",10).unwrap();assert!(answer.contains("shared label")&&!answer.contains("private label"));
        assert!(!router.handle_at(43,"/linked_tasks",10).unwrap().contains("shared label"));
        let current=local.execute_at(LocalAction::Planner(PlannerAction::CurrentProfile),10).unwrap();assert!(current.contains("private"));
        assert!(ui.unlink());assert!(router.linked_profile().unwrap().is_none());
        select(&mut ui,"shared",42,true);assert!(ui.confirm(&local));
        ui.end(Some(&local));assert!(router.linked_profile().unwrap().is_none());assert!(router.link_profile(42,"shared").is_err());
        let fresh=ui.begin(Some(&local),ids).unwrap();assert!(fresh.linked_profile().unwrap().is_none());assert!(!ui.consent);
    }
    #[test]
    fn link_card_fits_phone_width_before_and_after_consent(){
        let local=LocalSaas::new(1).unwrap();let mut link=LinkUi::default();
        link.begin(Some(&local),BTreeSet::from([123456789012345,42]));
        let ctx=egui::Context::default();design::configure(&ctx);
        for linked in [false,true] {
            if linked{select(&mut link,"default",42,true);assert!(link.confirm(&local));}else{select(&mut link,"default",123456789012345,false);}
            let mut used=(0.0_f32,0.0_f32);
            let output=ctx.run(egui::RawInput{screen_rect:Some(egui::Rect::from_min_size(egui::pos2(0.,0.),egui::vec2(360.,800.))),..Default::default()},|ctx|{
                egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(egui::Margin::same(14))).show(ctx,|ui|{
                    egui::ScrollArea::vertical().auto_shrink([false,false]).show(ui,|ui|{let available=ui.available_width();ui.set_min_width(available);link.draw(ui,Some(&local),true,false);used=(available,ui.min_rect().width());});
                });
            });
            assert!(!output.shapes.is_empty());assert!(used.0.is_finite()&&used.1<=used.0+4.0,"link card overflows: {:?}",used);
        }
    }
}
