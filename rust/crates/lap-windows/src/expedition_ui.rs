//! Independent, bounded offline models. No device handle, token or account state.
use eframe::egui;
use lap_field_guide::expeditions;
const MODES:[(&str,&str);4]=[("caravan","Караваны"),("covert","Тайные операции"),("gather","Сбор на карте"),("thieves","Золотые воры")];
const LOOT:[(&str,&str);9]=[("shard","Осколки"),("antitoxin","Противоядие"),("grain","Зерно"),("timber","Древесина"),("herb","Травы"),("resources","Набор ресурсов"),("coin","Монеты"),("order","Приказ"),("gear","Сундук снаряжения")];
const CAR_CASES:&[(&str,&str)]=&[("win","Победа"),("loss","Поражение"),("pending","В пути"),("unknown","Нет подтверждения"),("empty","Нет цели")];
const OPS_CASES:&[(&str,&str)]=&[("success","Квитанция"),("timer","Таймер идёт"),("ready","Сундук готов"),("pending","В пути"),("missing","Цель исчезла"),("lost","Поражение"),("limit","Лимит"),("ally","Союзник"),("mine","Своя операция"),("cancel","Отмена")];
const GATHER_CASES:&[(&str,&str)]=&[("complete","Возвращение с грузом"),("pending","Отряд занят"),("unknown","Неизвестно"),("lost","Отряд потерян"),("cancel","Отмена")];
const THIEF_CASES:&[(&str,&str)]=&[("lost","До потери отряда"),("pending","Бой не окончен"),("return","Возвращение"),("stamina","Нет выносливости"),("unknown","Неизвестно"),("cap","Лимит цикла"),("cancel","Отмена")];
/// A short local worksheet for comparing observed cargo without fabricating a victory.
#[derive(Default)]
struct CargoRow { owner:usize, availability:usize, known:bool, units:[u32;9] }
pub struct Ui {
    rows:Vec<CargoRow>, owner_server:String, relation:usize, chest:usize, attempts:String,
    mode:usize, case:usize, loot:Vec<usize>, home:String, target:String, rounds:u8, goals:[u32;3], order:usize, result:Option<String>,
}
impl Default for Ui{fn default()->Self{Self{rows:vec![CargoRow::default(),CargoRow::default()],owner_server:String::new(),relation:0,chest:0,attempts:String::new(),mode:0,case:0,loot:vec![0,1],home:String::new(),target:String::new(),rounds:8,goals:[250,150,50],order:0,result:None}}}
impl Ui {
    fn cases(&self)->&'static [(&'static str,&'static str)]{[CAR_CASES,OPS_CASES,GATHER_CASES,THIEF_CASES][self.mode]}
    fn args(&self)->Vec<String>{
        let id=self.cases()[self.case].0.to_owned();
        let limit=self.rounds.to_string();
        let tail=match self.mode{
            0=>vec![self.loot.iter().map(|&i|LOOT[i].0).collect::<Vec<_>>().join(","),id],
            1=>[&self.home,&self.target].iter().map(|s|if s.trim().is_empty(){"?"}else{s.trim()}.to_owned()).chain(std::iter::once(id)).collect(),
            2=>{let keys=["grain","timber","herb"];let goals=(0..3).map(|offset|(self.order+offset)%3).filter(|&i|self.goals[i]>0).map(|i|format!("{}:{}",keys[i],self.goals[i])).collect::<Vec<_>>().join(",");vec![goals,id,limit]},
            _=>vec![id,limit],
        };
        std::iter::once(MODES[self.mode].0.to_owned()).chain(tail).collect()
    }
    fn compare(&mut self,ui:&mut egui::Ui){
        use lap_field_guide::caravan::{Availability,Owner,Good,Candidate,rank};
        const OWN:[(&str,Owner);4]=[("Неизвестно",Owner::Unknown),("Чужой игрок",Owner::Foreign),("Мой",Owner::Own),("Союзник",Owner::Ally)];
        const STATE:[(&str,Availability);4]=[("Неизвестно",Availability::Unknown),("Доступен",Availability::Open),("Защищён",Availability::Protected),("Завершён",Availability::Arrived)];
        ui.small("Калькулятор по вашим наблюдениям. Здесь нет сканирования карты. Номер карточки — локальная метка, а не идентификатор игрока.");
        for (i,row) in self.rows.iter_mut().enumerate(){ui.push_id(("cargo",i),|ui|{
            ui.strong(format!("Карточка {}",i+1));
            egui::ComboBox::from_id_salt("owner").selected_text(OWN[row.owner].0).show_ui(ui,|ui|for(j,(s,_))in OWN.iter().enumerate(){ui.selectable_value(&mut row.owner,j,*s);});
            egui::ComboBox::from_id_salt("availability").selected_text(STATE[row.availability].0).show_ui(ui,|ui|for(j,(s,_))in STATE.iter().enumerate(){ui.selectable_value(&mut row.availability,j,*s);});
            for &j in &self.loot{ui.horizontal(|ui|{ui.label(LOOT[j].1);ui.add(egui::DragValue::new(&mut row.units[j]).range(0..=u32::MAX));});}
            ui.checkbox(&mut row.known,"Состояние и груз проверены");
        });}
        ui.horizontal(|ui|{if ui.add_enabled(self.rows.len()<10,egui::Button::new("+ Карточка")).clicked(){self.rows.push(Default::default());}
            if ui.add_enabled(self.rows.len()>1,egui::Button::new("Убрать последнюю")).clicked(){self.rows.pop();}});
        let cards=self.rows.iter().enumerate().map(|(i,row)|Candidate{id:(i+1) as u32,owner:OWN[row.owner].1,state:STATE[row.availability].1,complete_fresh_manifest:row.known,cargo:row.units}).collect::<Vec<_>>();
        let preferences=self.loot.iter().map(|&j|Good::ALL[j]).collect::<Vec<_>>();
        match rank(&cards,&preferences){
            Some(c)=>{ui.label(format!("По выбранным приоритетам: карточка {}. Добыча не гарантирована.",c.id));}
            None=>{ui.label("Нет проверенного подходящего каравана.");}
        }
    }
    fn compare_covert(&mut self,ui:&mut egui::Ui){
        let relations=[("?","Не установлено"),("other","Чужой игрок"),("self","Моя операция"),("ally","Союзник")];
        let states=[("?","Неизвестно"),("ready","Сундук готов"),("timer","Таймер идёт")];
        ui.small("Номер карты сам по себе не подтверждает сервер владельца. Вводите наблюдения с одной актуальной карточки.");
        ui.label("Сервер владельца операции");
        ui.add(egui::TextEdit::singleline(&mut self.owner_server).hint_text("Номер").char_limit(10).desired_width(140.));
        egui::ComboBox::from_id_salt("covert-owner").selected_text(relations[self.relation].1).show_ui(ui,|ui|for(i,(_,label))in relations.iter().enumerate(){ui.selectable_value(&mut self.relation,i,*label);});
        egui::ComboBox::from_id_salt("covert-chest").selected_text(states[self.chest].1).show_ui(ui,|ui|for(i,(_,label))in states.iter().enumerate(){ui.selectable_value(&mut self.chest,i,*label);});
        ui.label("Остаток попыток");
        ui.add(egui::TextEdit::singleline(&mut self.attempts).hint_text("Число").char_limit(3).desired_width(90.));
        fn val(s:&str)->&str{if s.trim().is_empty(){"?"}else{s.trim()}}
        let input=["covert","check",val(&self.home),val(&self.target),val(&self.owner_server),relations[self.relation].0,states[self.chest].0,val(&self.attempts)];
        ui.label(expeditions::run(&input).unwrap_or_else(String::from));
    }
    fn body(&mut self,ui:&mut egui::Ui)->egui::Response{
        let previous=self.args();
        ui.label("Только локальная модель. Состояния ниже имитируются; игровые отряды и ресурсы не меняются.");
        let old_mode=self.mode;
        egui::ComboBox::from_id_salt("exp-mode").selected_text(MODES[self.mode].1).show_ui(ui,|ui|{
            for(i,(_,label)) in MODES.iter().enumerate(){ui.selectable_value(&mut self.mode,i,*label);}
        });
        if old_mode!=self.mode{self.case=0;self.result=None;}
        match self.mode{
            0=>{ui.label("Приоритет добычи: выберите по порядку. Повторный клик убирает ресурс.");
                ui.horizontal_wrapped(|ui|for (i,(_,label)) in LOOT.iter().enumerate(){let pos=self.loot.iter().position(|k|*k==i);
                    let text=pos.map_or_else(||label.to_string(),|j|format!("{}. {label}",j+1));
                    if ui.selectable_label(pos.is_some(),text).clicked(){if let Some(j)=pos{self.loot.remove(j);}else{self.loot.push(i);}}
                });
                ui.collapsing("Сравнить свои карточки",|ui|self.compare(ui));
            }
            1=>{for(label,value)in[("Свой сервер",&mut self.home),("Сервер на карте",&mut self.target)]{
                ui.label(label);ui.add(egui::TextEdit::singleline(value).hint_text("Номер, иначе неизвестно").char_limit(10).desired_width(140.));
            }ui.small("Неизвестный или совпадающий номер не разрешает рейд даже в стенде.");ui.collapsing("Проверить свою карточку операции",|ui|self.compare_covert(ui));}
            2=>{ui.label("Целевые запасы стенда (0 — пропустить):");for(i,label)in["Зерно","Древесина","Травы"].iter().enumerate(){ui.horizontal(|ui|{
                ui.selectable_value(&mut self.order,i,*label);ui.add(egui::DragValue::new(&mut self.goals[i]).range(0..=99999));
            });}ui.small("Выбранный ресурс проверяется первым.");}
            _=>{ui.label("Одиночный золотой вор. Босс альянса не участвует. Поражение и потеря отряда — разные состояния.");}
        }
        let cases=self.cases();
        egui::ComboBox::from_id_salt("exp-state").selected_text(cases[self.case].1).show_ui(ui,|ui|{
            for(i,(_,label))in cases.iter().enumerate(){ui.selectable_value(&mut self.case,i,*label);}
        });
        if self.mode>=2{ui.horizontal(|ui|{ui.label("Макс. циклов");ui.add(egui::DragValue::new(&mut self.rounds).range(1..=if self.mode==2{32}else{64}));});}
        let args=self.args();
        if previous!=args{self.result=None;}
        let button=ui.button("Выполнить на стенде");
        if button.clicked(){
            let words=args.iter().map(String::as_str).collect::<Vec<_>>();
            self.result=Some(expeditions::run(&words).unwrap_or_else(String::from));
        }
        if let Some(result)=&self.result{ui.separator();ui.label(result);}
        button
    }
    pub fn show(&mut self,ui:&mut egui::Ui){ui.collapsing("Экспедиции · стенд",|ui|{self.body(ui);});}
}
#[cfg(test)]mod tests{
    use super::*;
    #[test]fn real_run_button_routes_every_scenario_without_android(){
        for mode in 0..4{
            let mut view=Ui{mode,home:"244".into(),target:"243".into(),..Default::default()};let ctx=egui::Context::default();
            let rect=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(390.,820.));
            let mut at=egui::Pos2::ZERO;
            let mut frame=|time,events|{let input=egui::RawInput{screen_rect:Some(rect),time:Some(time),events,..Default::default()};
                let _=ctx.run(input,|ctx|{egui::CentralPanel::default().show(ctx,|ui|at=view.body(ui).rect.center());});at};
            let pos=frame(0.,vec![]);
            for (i,p) in [true,false].into_iter().enumerate(){frame(0.1+i as f64/10.,vec![egui::Event::PointerMoved(pos),egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed:p,modifiers:Default::default()}]);}
            assert!(view.result.as_deref().is_some_and(|s|s.starts_with("Локальный стенд")), "mode {mode}: {:?}",view.result);
        }
    }
}

