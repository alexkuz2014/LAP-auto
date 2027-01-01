//! Independent, bounded offline models. No device handle, token or account state.
use crate::design::{self, Icon};
use eframe::egui;
use lap_field_guide::expeditions;
mod covert_result;

const MODES:[(&str,&str,Icon);4]=[("caravan","Караваны",Icon::Caravan),("covert","Тайные операции",Icon::Covert),("gather","Сбор на карте",Icon::Harvest),("thieves","Золотые воры",Icon::Pursuit)];
const LOOT:[(&str,&str);9]=[("shard","Осколки"),("antitoxin","Противоядие"),("grain","Зерно"),("timber","Древесина"),("herb","Травы"),("resources","Набор ресурсов"),("coin","Монеты"),("order","Приказ"),("gear","Сундук снаряжения")];
const CAR_CASES:&[(&str,&str)]=&[("win","Победа"),("loss","Поражение"),("pending","В пути"),("unknown","Нет подтверждения"),("empty","Нет цели")];
const OPS_CASES:&[(&str,&str)]=&[("success","Квитанция"),("timer","Таймер идёт"),("ready","Сундук готов"),("pending","В пути"),("missing","Цель исчезла"),("lost","Поражение"),("limit","Лимит"),("ally","Союзник"),("mine","Своя операция"),("cancel","Отмена")];
const GATHER_CASES:&[(&str,&str)]=&[("complete","Возвращение с грузом"),("pending","Отряд занят"),("unknown","Неизвестно"),("lost","Отряд потерян"),("cancel","Отмена")];
const THIEF_CASES:&[(&str,&str)]=&[("lost","До потери отряда"),("pending","Бой не окончен"),("return","Возвращение"),("stamina","Нет выносливости"),("unknown","Неизвестно"),("cap","Лимит цикла"),("cancel","Отмена")];
/// A short local worksheet for comparing observed cargo without fabricating a victory.
#[derive(Default)]
struct CargoRow { owner:usize, availability:usize, known:bool, units:[u32;9] }
pub struct Ui {
    covert_result:covert_result::Form, rows:Vec<CargoRow>, owner_server:String, relation:usize, chest:usize, attempts:String,
    mode:usize, case:usize, loot:Vec<usize>, home:String, target:String, rounds:u8, goals:[u32;3], order:usize, result:Option<String>,
}
impl Default for Ui{fn default()->Self{Self{covert_result:Default::default(),rows:vec![CargoRow::default(),CargoRow::default()],owner_server:String::new(),relation:0,chest:0,attempts:String::new(),mode:0,case:0,loot:vec![0,1],home:String::new(),target:String::new(),rounds:8,goals:[250,150,50],order:0,result:None}}}
fn field(ui:&mut egui::Ui,label:&str,value:&mut String,hint:&str,limit:usize){
    design::muted(ui,label);
    ui.add(egui::TextEdit::singleline(value).hint_text(hint).char_limit(limit).desired_width(ui.available_width()));
}
fn select(ui:&mut egui::Ui,id:&str,current:&mut usize,labels:&[&str]){
    egui::ComboBox::from_id_salt(id).width(ui.available_width()).selected_text(labels[*current]).show_ui(ui,|ui|{
        for (i,label) in labels.iter().enumerate(){ui.selectable_value(current,i,*label);}
    });
}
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
        design::muted(ui,"Вводите наблюдения с актуальных карточек. Номер здесь — местная метка, не ID игрока.");
        for (i,row) in self.rows.iter_mut().enumerate(){ui.push_id(("cargo",i),|ui|{
            ui.separator();ui.strong(format!("Карточка {}",i+1));
            design::muted(ui,"Владелец"); select(ui,"owner",&mut row.owner,&OWN.map(|v|v.0));
            design::muted(ui,"Статус"); select(ui,"availability",&mut row.availability,&STATE.map(|v|v.0));
            for &j in &self.loot{ui.horizontal_wrapped(|ui|{ui.label(LOOT[j].1);ui.add(egui::DragValue::new(&mut row.units[j]).range(0..=u32::MAX));});}
            ui.checkbox(&mut row.known,"Состояние и груз проверены");
        });}
        ui.horizontal_wrapped(|ui|{if ui.add_enabled(self.rows.len()<10,egui::Button::new("+ Карточка")).clicked(){self.rows.push(Default::default());}
            if ui.add_enabled(self.rows.len()>1,egui::Button::new("Убрать последнюю")).clicked(){self.rows.pop();}});
        let cards=self.rows.iter().enumerate().map(|(i,row)|Candidate{id:(i+1) as u32,owner:OWN[row.owner].1,state:STATE[row.availability].1,complete_fresh_manifest:row.known,cargo:row.units}).collect::<Vec<_>>();
        let preferences=self.loot.iter().map(|&j|Good::ALL[j]).collect::<Vec<_>>();
        let text=match rank(&cards,&preferences){
            Some(c)=>format!("По приоритетам: карточка {}. Добыча не гарантирована.",c.id),
            None=>"Нет проверенного подходящего каравана.".to_owned(),
        };
        design::notice(ui,"Ручной расчёт",&text,design::VIOLET);
    }
    fn compare_covert(&mut self,ui:&mut egui::Ui){
        let relations=[("?","Не установлено"),("other","Чужой игрок"),("self","Моя операция"),("ally","Союзник")];
        let states=[("?","Неизвестно"),("ready","Сундук готов"),("timer","Таймер идёт")];
        design::muted(ui,"Номер карты сам по себе не подтверждает сервер владельца.");
        field(ui,"Сервер владельца",&mut self.owner_server,"Номер",10);
        design::muted(ui,"Владелец");select(ui,"covert-owner",&mut self.relation,&relations.map(|v|v.1));
        design::muted(ui,"Состояние сундука");select(ui,"covert-chest",&mut self.chest,&states.map(|v|v.1));
        field(ui,"Осталось попыток",&mut self.attempts,"Число",3);
        fn val(s:&str)->&str{if s.trim().is_empty(){"?"}else{s.trim()}}
        let input=["covert","check",val(&self.home),val(&self.target),val(&self.owner_server),relations[self.relation].0,states[self.chest].0,val(&self.attempts)];
        design::notice(ui,"Ручная проверка",&expeditions::run(&input).unwrap_or_else(String::from),design::VIOLET);
    }
    fn body(&mut self,ui:&mut egui::Ui)->egui::Response{
        let previous=self.args();
        design::badge(ui,"Локальная модель",design::VIOLET);
        design::muted(ui,"Не управляет игрой. Выберите механику и проверяемое состояние.");
        let old_mode=self.mode;
        let width=(ui.available_width()-ui.spacing().item_spacing.x)/2.;
        for row in 0..2 {ui.horizontal(|ui|for i in row*2..row*2+2 {
            let (_,label,icon)=MODES[i];
            if design::choice_tile(ui,label,icon,self.mode==i,width).clicked(){self.mode=i;}
        });}
        if old_mode!=self.mode{self.case=0;self.result=None;if self.mode==2{self.rounds=self.rounds.min(32);}}
        ui.separator();
        match self.mode{
            0=>{ui.strong("Приоритет груза");
                design::muted(ui,"Порядок выбора задаёт приоритет. Нажмите повторно, чтобы убрать.");
                ui.horizontal_wrapped(|ui|for (i,(_,label)) in LOOT.iter().enumerate(){let pos=self.loot.iter().position(|k|*k==i);
                    let text=pos.map_or_else(||label.to_string(),|j|format!("{}. {label}",j+1));
                    if ui.add(egui::Button::new(text).selected(pos.is_some()).min_size(egui::vec2(65.,32.))).clicked(){if let Some(j)=pos{self.loot.remove(j);}else{self.loot.push(i);}}
                });
                if self.loot.is_empty(){design::muted(ui,"Выберите хотя бы один ресурс.");}
            }
            1=>{ui.strong("Проверка другого сервера");
                field(ui,"Свой сервер",&mut self.home,"Номер своего сервера",10);
                field(ui,"Сервер цели",&mut self.target,"Номер другого сервера",10);
                design::muted(ui,"Неизвестный или совпадающий номер не разрешает рейд даже в стенде.");}
            2=>{ui.strong("Целевые запасы стенда");for(i,label)in["Зерно","Древесина","Травы"].iter().enumerate(){ui.horizontal_wrapped(|ui|{
                ui.selectable_value(&mut self.order,i,*label);ui.add(egui::DragValue::new(&mut self.goals[i]).range(0..=99999));
            });}design::muted(ui,"0 — пропустить. Выбранный ресурс проверяется первым.");}
            _=>{ui.strong("Одиночный золотой вор");design::muted(ui,"Поражение и потеря отряда — разные состояния. Босс альянса не участвует.");}
        }
        ui.separator();
        design::muted(ui,"Состояние для моделирования");
        let labels=self.cases().iter().map(|v|v.1).collect::<Vec<_>>();
        select(ui,"exp-state",&mut self.case,&labels);
        if self.mode>=2{ui.horizontal_wrapped(|ui|{ui.label("Макс. циклов");ui.add(egui::DragValue::new(&mut self.rounds).range(1..=if self.mode==2{32}else{64}));});}
        let args=self.args();
        if previous!=args{self.result=None;self.covert_result.invalidate();}
        let enabled=self.mode!=0||!self.loot.is_empty();
        let button=design::action(ui,"Выполнить на стенде",Icon::Play,true,enabled);
        if button.clicked(){
            let words=args.iter().map(String::as_str).collect::<Vec<_>>();
            self.result=Some(expeditions::run(&words).unwrap_or_else(String::from));
        }
        if let Some(result)=&self.result{design::notice(ui,"Результат модели",result,design::VIOLET);}
        if self.mode<=1 {
            ui.separator();
            if self.mode==0{ui.collapsing("Сравнить карточки вручную",|ui|self.compare(ui));}
            else{
                ui.collapsing("Проверить операцию вручную",|ui|self.compare_covert(ui));
                ui.collapsing("Сверить результат налёта",|ui|self.covert_result.show(ui,&self.home));
            }
        }
        button
    }
    pub fn show(&mut self,ui:&mut egui::Ui){ui.collapsing("Экспедиции · стенд",|ui|{self.body(ui);});}
}
#[cfg(test)]mod tests{
    use super::*;
    fn text_at(out:&egui::FullOutput,label:&str)->Option<egui::Pos2>{
        out.shapes.iter().find_map(|s|match &s.shape{
            egui::Shape::Text(t) if t.galley.text()==label=>{let p=t.visual_bounding_rect().center();s.clip_rect.contains(p).then_some(p)},
            _=>None,
        })
    }
    #[test]fn real_run_button_routes_every_scenario_without_android(){
        for w in [360.,390.,420.] {
            let mut view=Ui{home:"244".into(),target:"243".into(),..Default::default()};
            let ctx=egui::Context::default();design::configure(&ctx);ctx.style_mut(|s|s.animation_time=0.);
            let rect=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(w,1050.));
            let mut t=0.;
            fn frame(view:&mut Ui,ctx:&egui::Context,rect:egui::Rect,t:&mut f64,events:Vec<egui::Event>)->egui::FullOutput{
                *t+=0.1;
                ctx.run(egui::RawInput{screen_rect:Some(rect),time:Some(*t),events,..Default::default()},|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        let width=ui.available_width();design::card(ui,|ui|{view.body(ui);});
                        assert!(ui.min_rect().width()<=width+2.,"layout overflow at {}",rect.width());
                    });
                })
            }
            let click=|view:&mut Ui,t:&mut f64,label:&str|{
                let out=frame(view,&ctx,rect,t,vec![]);
                let pos=text_at(&out,label).unwrap_or_else(||panic!("missing {label} at {w}"));
                for pressed in [true,false]{frame(view,&ctx,rect,t,vec![egui::Event::PointerMoved(pos),egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:Default::default()}]);}
            };
            for (mode,(_,label,_)) in MODES.iter().enumerate(){
                click(&mut view,&mut t,label);assert_eq!(view.mode,mode);
                assert!(view.result.is_none());
                click(&mut view,&mut t,"Выполнить на стенде");
                assert!(view.result.as_deref().is_some_and(|s|s.starts_with("Локальный стенд")), "mode {mode}, width {w}: {:?}",view.result);
            }
        }
    }
}
