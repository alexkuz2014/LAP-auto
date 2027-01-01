//! Explicit manual comparison of two observations. No device handle; no input
//! capture; the backend, not UI labels, validates the receipt and eligibility.
use super::{field, select};
use crate::design::{self, Icon};
use eframe::egui;
const RESOURCE:[(&str,&str);11]=[("gearstone","Камни снаряжения"),("skill","Значки навыка"),("shard","Осколки"),("antitoxin","Противоядие"),("diamond","Алмазы"),("grain","Зерно"),("timber","Древесина"),("herb","Травы"),("secret","Тайная награда"),("coin","Монеты альянса"),("speedup","Ускорения")];
const RULE:[(&str,&str);3]=[("?","Не установлено"),("allowed","Разрешено"),("blocked","Запрещено")];
const OWNER:[(&str,&str);4]=[("?","Неизвестно"),("other","Чужой игрок"),("self","Моя операция"),("ally","Союзник")];
const PERSONAL:[(&str,&str);3]=[("?","Не установлено"),("new","Не грабил сегодня"),("used","Уже грабил сегодня")];
const CHEST:[(&str,&str);3]=[("?","Неизвестно"),("ready","Сундук готов"),("timer","Таймер идёт")];
const OUTCOME:[(&str,&str);7]=[("?","Неизвестно"),("pending","В процессе"),("missing","Цель исчезла"),("refused","Отказ"),("ownreceipt","Награда собственной операции"),("timer","Таймер идёт"),("receipt","Отчёт чужой операции")];
#[derive(Default)] struct Before {map:String,owner:String,id:String,attempts:String,used:String,rule:usize,relation:usize,personal:usize,chest:usize,fresh:bool}
#[derive(Default)] struct After {map:String,owner:String,id:String,attempts:String,outcome:usize,fresh:bool}
#[derive(Default)] struct Loot{item:usize,qty:String}
pub(super) struct Form { before:Before,after:After,same_context:bool,loot:Vec<Loot>,result:Option<String> }
impl Default for Form { fn default()->Self {Self{before:Before::default(),after:After::default(),same_context:false,loot:vec![Loot::default()],result:None}} }
fn val(s:&str)->String{s.trim().parse::<u32>().ok().map_or_else(||"?".into(),|n|n.to_string())}
impl Form {
    fn args(&self,home:&str)->Vec<String>{
        let b=&self.before;let a=&self.after;
        let fresh=|is_fresh|if is_fresh && self.same_context{"fresh"}else{"?"};
        let before=[val(&b.map),val(&b.owner),val(&b.id),RULE[b.rule].0.into(),OWNER[b.relation].0.into(),val(&b.attempts),val(&b.used),fresh(b.fresh).into(),PERSONAL[b.personal].0.into(),CHEST[b.chest].0.into()].join("/");
        let outcome=if a.outcome==6{format!("receipt:{}",self.loot.iter().map(|l|format!("{}:{}",RESOURCE[l.item].0,val(&l.qty))).collect::<Vec<_>>().join("+"))}else{OUTCOME[a.outcome].0.into()};
        let after=[val(&a.map),val(&a.owner),val(&a.id),val(&a.attempts),fresh(a.fresh).into(),outcome].join("/");
        vec!["covert".into(),"compare".into(),val(home),before,after]
    }
    pub(super) fn show(&mut self,ui:&mut egui::Ui,home:&str){
        let previous=self.args(home);
        design::muted(ui,"Заполните два наблюдения об одной чужой операции. Номер операции — ваша локальная метка. Отчёт не равен исчезнувшей цели.");
        ui.checkbox(&mut self.same_context,"Оба наблюдения: один профиль и игровой день");
        ui.strong("До · карточка цели");
        field(ui,"Карта цели",&mut self.before.map,"Сервер",10);field(ui,"Сервер владельца",&mut self.before.owner,"Номер",10);
        field(ui,"Метка операции",&mut self.before.id,"Число",10);
        design::muted(ui,"Правила сервера");select(ui,"rule",&mut self.before.rule,&RULE.map(|v|v.1));
        design::muted(ui,"Владелец операции");select(ui,"owner",&mut self.before.relation,&OWNER.map(|v|v.1));
        field(ui,"Мои оставшиеся попытки грабежа",&mut self.before.attempts,"Число",3);
        field(ui,"Уже использовано на этом сундуке",&mut self.before.used,"0–3",1);
        design::muted(ui,"Личная попытка по этой операции");select(ui,"personal",&mut self.before.personal,&PERSONAL.map(|v|v.1));
        design::muted(ui,"Состояние сундука");select(ui,"chest",&mut self.before.chest,&CHEST.map(|v|v.1));
        ui.checkbox(&mut self.before.fresh,"Это актуальное наблюдение до попытки");
        ui.separator();ui.strong("После · результат");
        field(ui,"Карта цели",&mut self.after.map,"Сервер",10);field(ui,"Сервер владельца",&mut self.after.owner,"Номер",10);
        field(ui,"Метка операции",&mut self.after.id,"Число",10);field(ui,"Мои оставшиеся попытки грабежа",&mut self.after.attempts,"Число",3);
        ui.checkbox(&mut self.after.fresh,"Это актуальное наблюдение после попытки");
        design::muted(ui,"Что подтверждает экран?");select(ui,"outcome",&mut self.after.outcome,&OUTCOME.map(|v|v.1));
        if self.after.outcome==6 {
            design::muted(ui,"Запишите только явно полученные предметы из отчёта, а не предпросмотр награды.");
            for (i,l) in self.loot.iter_mut().enumerate(){ui.push_id(("loot",i),|ui|{
                select(ui,"item",&mut l.item,&RESOURCE.map(|v|v.1));field(ui,"Количество",&mut l.qty,"Число",10);
            });}
            ui.horizontal_wrapped(|ui|{
                if ui.add_enabled(self.loot.len()<RESOURCE.len(),egui::Button::new("+ Предмет")).clicked(){self.loot.push(Loot::default());}
                if ui.add_enabled(self.loot.len()>1,egui::Button::new("Убрать последний")).clicked(){self.loot.pop();}
            });
        }
        let args=self.args(home);
        if args!=previous{self.result=None;}
        if design::action(ui,"Сверить два наблюдения",Icon::Search,true,true).clicked(){
            let refs=args.iter().map(String::as_str).collect::<Vec<_>>();
            self.result=Some(lap_field_guide::expeditions::run(&refs).unwrap_or_else(String::from));
        }
        if let Some(result)=&self.result{design::notice(ui,"Ручная проверка · без действий",result,design::VIOLET);}
    }
    pub(super) fn invalidate(&mut self){self.result=None;}
}
#[cfg(test)]mod tests{
    use super::*;
    #[test]fn real_compare_button_calls_backend_and_requires_fresh_matching_evidence(){
        let mut f=Form::default();f.same_context=true;f.before.fresh=true;f.after.fresh=true;
        f.before.map="243".into();f.before.owner="243".into();f.before.id="17".into();f.before.rule=1;f.before.relation=1;f.before.attempts="5".into();f.before.used="1".into();f.before.personal=1;f.before.chest=1;
        f.after.map="243".into();f.after.owner="243".into();f.after.id="17".into();f.after.attempts="4".into();f.after.outcome=6;f.loot[0].qty="20".into();
        let ctx=egui::Context::default();design::configure(&ctx);ctx.style_mut(|s|s.animation_time=0.);
        let mut t=0.;let mut frame=|f:&mut Form,events|{
            t+=0.1;ctx.run(egui::RawInput{screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(360.,1900.))),time:Some(t),events,..Default::default()},|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{let avail=ui.available_width();design::card(ui,|ui|{f.show(ui,"244");});assert!(ui.min_rect().width()<=avail+2.);});
            })
        };
        for valid in [true,false]{
            f.same_context=valid;
            let o=frame(&mut f,vec![]);
            let pos=o.shapes.iter().find_map(|s|match &s.shape{egui::Shape::Text(t) if t.galley.text()=="Сверить два наблюдения"=>Some(t.visual_bounding_rect().center()),_=>None}).unwrap();
            for pressed in [true,false]{frame(&mut f,vec![egui::Event::PointerMoved(pos),egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:Default::default()}]);}
            assert_eq!(f.result.as_deref().is_some_and(|s|s.contains("получена квитанция чужой операции")),valid,"{:?}",f.result);
            if !valid{assert!(f.result.as_deref().unwrap_or_default().contains("Не подтверждено"));}
        }
    }
    #[test]fn unknown_defaults_cannot_fabricate_freshness_or_receipt(){
        let mut f=Form::default();f.before.fresh=true;f.after.fresh=true;
        assert_eq!(f.args("244"),vec!["covert","compare","244","?/?/?/?/?/?/?/?/?/?","?/?/?/?/?/?"]);
        f.same_context=true;f.before.map="243".into();f.before.owner="243".into();f.before.id="17".into();f.before.rule=1;f.before.relation=1;f.before.attempts="5".into();f.before.used="1".into();f.before.personal=1;f.before.chest=1;
        f.after.map="243".into();f.after.owner="243".into();f.after.id="17".into();f.after.attempts="4".into();f.after.outcome=6;f.loot[0].qty="20".into();
        assert_eq!(f.args("244"),vec!["covert","compare","244","243/243/17/allowed/other/5/1/fresh/new/ready","243/243/17/4/fresh/receipt:gearstone:20"]);
        f.after.id="17/4".into();assert!(f.args("244")[4].contains("243/243/?/4"));
    }
}
