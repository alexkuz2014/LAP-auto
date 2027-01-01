//! Built-in game screen recognition. No input sender in this surface.
//! Separate snapshots are read only as the result of a deliberate user action.
use crate::design::{self,Icon};
use eframe::egui;
use lap_field_guide::{Finding,Focus,city_stock_sim as stock,reader::{default_provider,read_png_focused,Language}};
use std::{path::PathBuf,sync::mpsc::{self,Receiver},thread};
pub type Answer=Result<Option<Finding>,&'static str>;
enum FileAnswer{Single(Answer),Pair(Result<&'static str,&'static str>)}
pub struct Guide{
    pub lang:Language,
    pub focus:Focus,
    expeditions:crate::expedition_ui::Ui,
    world_plan:crate::world_plan_ui::WorldPlanUi,
    pub result:Option<Answer>,
    path:String,
    after:String,
    pair_message:Option<&'static str>,
    pub demo_message:Option<String>,
    job:Option<Receiver<FileAnswer>>,
}
/// Keep the result short enough for the phone-sized viewport; full ledger is
/// available through the CLI / Telegram. Never invent a delta if either read failed.
fn model_receipts(reports:Vec<stock::CollectionReport>)->String{
    reports.into_iter().map(|r|match (r.verified(),r.before,r.after){
        (true,Some(b),Some(a))=>format!("{}: +{} · {} → {}",r.resource.name_ru(),b.ready,b.stored,a.stored),
        _=>format!("{}: не подтверждено",r.resource.name_ru())
    }).collect::<Vec<_>>().join("\n")
}
impl Default for Guide{fn default()->Self{Self{lang:Language::Russian,focus:Focus::Any,expeditions:Default::default(),world_plan:Default::default(),result:None,demo_message:None,path:String::new(),after:String::new(),pair_message:None,job:None}}}
impl Guide{
    pub fn reset(&mut self){self.expeditions=Default::default();self.world_plan=Default::default();self.focus=Focus::Any;self.result=None;self.job=None;self.path.clear();self.after.clear();self.pair_message=None;self.demo_message=None;}
    fn language(&mut self,ui:&mut egui::Ui){
        let before=(self.focus,self.lang);
        egui::ComboBox::from_id_salt("inspect-resource").width(ui.available_width()).selected_text(self.focus.label()).show_ui(ui,|ui|{
            for item in Focus::ALL{ui.selectable_value(&mut self.focus,item,item.label());}
        });
        ui.horizontal(|ui|{
            design::muted(ui,"Язык игры");
            if ui.selectable_value(&mut self.lang,Language::Russian,"RU").changed() {self.result=None;}
            if ui.selectable_value(&mut self.lang,Language::English,"EN").changed() {self.result=None;}
        });
        if before!=(self.focus,self.lang){self.result=None;self.pair_message=None;}
    }
    fn poll(&mut self){
        if let Some(rx)=&self.job {match rx.try_recv(){
            Ok(FileAnswer::Single(a))=>{self.result=Some(a);self.pair_message=None;self.job=None;},
            Ok(FileAnswer::Pair(a))=>{self.result=None;self.pair_message=Some(a.unwrap_or_else(|e|e));self.job=None;},
            Err(mpsc::TryRecvError::Disconnected)=>{self.result=Some(Err("Не удалось выполнить локальный разбор."));self.job=None;},
            Err(mpsc::TryRecvError::Empty)=>{}
        }}
    }
    fn file(&mut self,ui:&mut egui::Ui){
        design::muted(ui,"Перетащите игровой PNG в окно или укажите его путь. Изображение остаётся на компьютере.");
        ui.add(egui::TextEdit::singleline(&mut self.path).desired_width(ui.available_width()).hint_text("Путь к игровому PNG").char_limit(4096));
        let dropped=ui.ctx().input(|i|i.raw.dropped_files.last().and_then(|f|f.path.clone()));
        if let Some(path)=dropped{self.path=path.to_string_lossy().to_string();}
        ui.add(egui::TextEdit::singleline(&mut self.after).desired_width(ui.available_width())
          .hint_text("Снимок ПОСЛЕ (необязательно)").char_limit(4096));
        let label=if self.after.trim().is_empty(){"Разобрать PNG"}else{"Сравнить до/после"};
        if design::action(ui,label,Icon::Search,false,!self.path.trim().is_empty()&&self.job.is_none()).clicked(){
            self.start_file();
        }
    }
    fn start_file(&mut self){
        let path=PathBuf::from(self.path.trim().trim_matches('"'));let lang=self.lang;let focus=self.focus;
        let after=self.after.trim().trim_matches('"').to_owned();
        let (tx,rx)=mpsc::channel();self.job=Some(rx);self.result=None;self.pair_message=None;
        thread::spawn(move||{let r=if after.is_empty(){
            FileAnswer::Single(default_provider(lang).and_then(|p|read_png_focused(&path,&p,focus)))
        }else{
            FileAnswer::Pair(default_provider(lang).and_then(|p|lap_field_guide::reader::compare_pngs_focused(&path,std::path::Path::new(&after),&p,focus)).map(|r|r.message))
        };let _=tx.send(r);});
    }
    pub fn panel(&mut self,ui:&mut egui::Ui,live:bool,busy:bool)->bool{
        self.poll();
        let mut scan=false;
        design::card(ui,|ui|{
            design::title(ui,Icon::Search,"Распознавание игры");
            design::muted(ui,if live{"Анализ одного свежего кадра, без действий в игре."}else{"Анализ игрового снимка без Android и Telegram."});
            let enabled=!busy&&self.job.is_none();
            if live{
                ui.add_enabled_ui(enabled,|ui|self.language(ui));
                if design::action(ui,"Распознать игровой экран",Icon::Search,true,enabled).clicked(){self.result=None;scan=true;}
            }else{
                ui.collapsing("Проверить по своему снимку (PNG)",|ui|{
                    ui.add_enabled_ui(enabled,|ui|self.language(ui));self.file(ui);
                });
            }
            if self.job.is_some(){ui.spinner();ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));}
            if let Some(text)=self.pair_message{design::notice(ui,"Сравнение кадров",text,design::VIOLET);}
            if let Some(a)=self.result {match a {
                Ok(Some(r))=>{ui.strong(r.scene);design::muted(ui,r.detail);if let Some(m)=r.measurement{ui.label(m.display());}if let Some(t)=r.target{ui.label(format!("{} · {}, {}",t.label,t.x,t.y));}},
                Ok(None)=>design::muted(ui,"Экран не распознан. Ничего не нажато. Проверьте язык и откройте игровой раздел."),
                Err(e)=>design::muted(ui,e),
            }}
        });
        if !live{self.models(ui,busy);}
        scan
    }
    /// Offline utilities sit below the real preview, so they cannot be mistaken
    /// for controls on a live Android frame or crowd its primary controls away.
    pub fn models(&mut self,ui:&mut egui::Ui,busy:bool){
        design::card(ui,|ui|{
            design::title(ui,Icon::Planner,"Учебные стенды и расчёты");
            design::muted(ui,"Стенды и расчёты · не меняют игру или аккаунт.");
            self.expeditions.show(ui);
            let enabled=!busy&&self.job.is_none();
            ui.collapsing("Город · стенд",|ui|{
                if design::action(ui,"Стенд: собрать три ресурса",Icon::Harvest,false,enabled).clicked(){self.demo_message=Some(model_receipts(stock::run_all()));}
                if design::action(ui,"Стенд: продукция мастерских",Icon::Planner,false,enabled).clicked(){self.demo_message=Some(model_receipts(stock::run_workshops()));}
                if design::action(ui,"Стенд: получить награду",Icon::Check,false,enabled).clicked(){self.demo_message=Some(lap_field_guide::daily_sim::run_demo().1.to_owned());}
                if let Some(text)=&self.demo_message{design::notice(ui,"Результат модели города",text,design::VIOLET);}
            });
            self.world_plan.show(ui);
        });
    }
}
