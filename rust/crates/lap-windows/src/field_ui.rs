//! Built-in game screen recognition. No input sender in this surface.
//! Separate snapshots are read only as the result of a deliberate user action.
use crate::design::{self,Icon};
use eframe::egui;
use lap_field_guide::{Finding,Focus,city_stock_sim as stock,reader::{default_provider,read_png_focused,Language}};
use std::{path::PathBuf,sync::mpsc::{self,Receiver},thread};
pub type Answer=Result<Option<Finding>,&'static str>;
enum FileAnswer{Single(Answer),Pair(Result<&'static str,&'static str>)}
// Keep the receiver until the worker has exited, even when its private view is
// closed. A late result then cannot leak into a new session or start a second
// concurrent OCR job under a newly selected profile.
struct FileJob{rx: Receiver<FileAnswer>, discard: bool}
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
    job:Option<FileJob>,
    #[cfg(test)] pub(super) picks:std::collections::VecDeque<Option<PathBuf>>,
}
/// Keep the result short enough for the phone-sized viewport; full ledger is
/// available through the CLI / Telegram. Never invent a delta if either read failed.
fn model_receipts(reports:Vec<stock::CollectionReport>)->String{
    reports.into_iter().map(|r|match (r.verified(),r.before,r.after){
        (true,Some(b),Some(a))=>format!("{}: +{} · {} → {}",r.resource.name_ru(),b.ready,b.stored,a.stored),
        _=>format!("{}: не подтверждено",r.resource.name_ru())
    }).collect::<Vec<_>>().join("\n")
}
impl Default for Guide{fn default()->Self{Self{lang:Language::Russian,focus:Focus::Any,expeditions:Default::default(),world_plan:Default::default(),result:None,demo_message:None,path:String::new(),after:String::new(),pair_message:None,job:None,#[cfg(test)]picks: Default::default()}}}
impl Guide{
    pub fn reset(&mut self){self.expeditions=Default::default();self.world_plan=Default::default();self.focus=Focus::Any;self.discard_inputs();self.path.clear();self.after.clear();self.pair_message=None;self.demo_message=None;}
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
        let Some(job)=self.job.as_ref() else{return};
        let answer=match job.rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => FileAnswer::Single(Err("Не удалось выполнить локальный разбор.")),
            Ok(value) => value,
        };
        let discard=job.discard;
        self.job=None;
        if discard{return;}
        match answer {
            FileAnswer::Single(a)=>{self.result=Some(a);self.pair_message=None;},
            FileAnswer::Pair(a)=>{self.result=None;self.pair_message=Some(a.unwrap_or_else(|e|e));},
        }
    }
    fn discard_inputs(&mut self){
        self.result=None;self.pair_message=None;
        if let Some(job)=self.job.as_mut(){job.discard=true;}
    }
    fn pick_png(&mut self)->Result<Option<PathBuf>, &'static str>{
        #[cfg(test)] if let Some(pick)=self.picks.pop_front(){return Ok(pick);}
        crate::native_file_dialog::choose_png()
    }
    fn open_one(&mut self){
        if self.job.is_some(){return;}
        match self.pick_png() {
            Ok(None)=>{}, // Cancelling does not clear a prior, deliberate selection.
            Ok(Some(p))=>self.read_selection(p),
            Err(reason)=>{self.discard_inputs();self.result=Some(Err(reason));}
        }
    }
    fn read_selection(&mut self,p:PathBuf){
        if self.job.is_some(){return;}
        if !p.extension().and_then(|s|s.to_str()).is_some_and(|ext|ext.eq_ignore_ascii_case("png")){
            self.discard_inputs();self.result=Some(Err("Нужен игровой снимок в формате PNG."));return;
        }
        let Some(path)=p.to_str().filter(|s|s.chars().count()<=4096) else {
            self.discard_inputs();self.result=Some(Err("Не удалось прочитать путь к снимку."));return;
        };
        self.path=path.to_owned();self.after.clear();self.start_file();
    }
    fn file(&mut self,ui:&mut egui::Ui){
        let enabled=self.job.is_none();
        let open=design::action(ui,"Открыть и разобрать PNG",Icon::Search,true,enabled);
        if open.clicked(){self.open_one();}
        design::muted(ui,"Или перетащите игровой PNG на кнопку. Снимок останется на компьютере.");
        // A drop anywhere else in the application is not consent to OCR.
        if enabled && open.contains_pointer(){
            let dropped=ui.ctx().input(|i|i.raw.dropped_files.last().and_then(|f|f.path.clone()));
            if let Some(p)=dropped{self.read_selection(p);}
        }
        ui.collapsing("Сравнить два снимка или указать путь",|ui| {
            ui.add_enabled_ui(self.job.is_none(), |ui|{
                let a=ui.add(egui::TextEdit::singleline(&mut self.path).desired_width(ui.available_width())
                    .hint_text("Путь к игровому PNG").char_limit(4096)).changed();
                let b=ui.add(egui::TextEdit::singleline(&mut self.after).desired_width(ui.available_width())
                    .hint_text("Снимок после (необязательно)").char_limit(4096)).changed();
                if a||b {self.discard_inputs();}
                let label=if self.after.trim().is_empty(){"Разобрать PNG"}else{"Сравнить до/после"};
                if design::action(ui,label,Icon::Search,false,!self.path.trim().is_empty()).clicked(){self.start_file();}
            });
        });
    }
    fn start_file(&mut self){
        if self.job.is_some(){return;}
        let path=PathBuf::from(self.path.trim().trim_matches('"'));let lang=self.lang;let focus=self.focus;
        let after=self.after.trim().trim_matches('"').to_owned();
        let (tx,rx)=mpsc::channel();self.job=Some(FileJob{rx,discard:false});self.result=None;self.pair_message=None;
        thread::spawn(move||{let r=if after.is_empty(){
            FileAnswer::Single(default_provider(lang).and_then(|p|read_png_focused(&path,&p,focus)))
        }else{
            FileAnswer::Pair(default_provider(lang).and_then(|p|lap_field_guide::reader::compare_pngs_focused(&path,std::path::Path::new(&after),&p,focus)).map(|r|r.message))
        };let _=tx.send(r);});
    }
    /// One source at a time. No simulation, coordinate controls or capture
    /// side effects from opening this page or selecting a language.
    pub fn home_sources(&mut self,ui:&mut egui::Ui,live:bool,busy:bool)->bool{
        self.poll();
        let enabled=!busy && self.job.is_none();
        ui.add_enabled_ui(enabled,|ui|self.language(ui));
        let scan=if live{
            design::action(ui,"Разобрать текущий кадр",Icon::Search,true,enabled).clicked()
        }else{ui.add_enabled_ui(!busy,|ui|self.file(ui));false};
        if busy || self.job.is_some(){ui.spinner();ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));}
        if let Some(text)=self.pair_message{design::notice(ui,"Сравнение кадров",text,design::VIOLET);}
        self.show_observation(ui,live);
        scan
    }
    pub fn panel(&mut self,ui:&mut egui::Ui,live:bool,busy:bool)->bool{
        self.poll();
        let mut scan=false;
        design::card(ui,|ui|{
            design::title(ui,Icon::Search,"Распознавание игры");
            design::muted(ui,if live{"Задания и подсказки обучения на одном свежем кадре. Без действий в игре."}else{"Распознайте задание или подсказку обучения по снимку. Android и Telegram не нужны."});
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
            self.show_observation(ui,live);
        });
        if !live{self.models(ui,busy);}
        scan
    }
    /// The inspector describes only this frame. It has no route to game input
    /// and never promotes a missing prompt to a learned or completed stage.
    fn show_observation(&self,ui:&mut egui::Ui,live:bool){
        if let Some(a)=self.result {match a {
            Ok(Some(r)) if lap_field_guide::tutorial::stage_of(&r).is_some()=>{
                // Labels and advice are fixed by the recognizer, never raw OCR.
                design::badge(ui,if live{"Кадр текущего Android"}else{"Выбранный снимок"},design::VIOLET);
                ui.strong(r.scene);
                ui.label(r.detail);
                design::muted(ui,if live{"После действия в игре распознайте новый кадр."}else{"Чтобы проверить следующий шаг, откройте новый снимок."});
            }
            Ok(Some(r))=>{ui.strong(r.scene);design::muted(ui,r.detail);if let Some(m)=r.measurement{ui.label(m.display());}if let Some(t)=r.target{ui.label(format!("{} · {}, {}",t.label,t.x,t.y));}},
            Ok(None) if self.focus==Focus::Tutorial=>design::notice(ui,"Шаг обучения не распознан","Проверьте язык и откройте кадр с подсказкой или заданием. Исчезновение подсказки не означает, что обучение закончено.",design::WARN),
            Ok(None)=>design::muted(ui,"Экран не распознан. Ничего не нажато. Проверьте язык и откройте игровой раздел."),
            Err(e)=>design::muted(ui,e),
        }}else if self.focus==Focus::Tutorial && self.job.is_none() && self.pair_message.is_none(){
            design::muted(ui,"Откройте кадр задания или подсказки. LAP покажет известный шаг, но не нажмёт за вас.");
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    fn draw(g:&mut Guide,ctx:&egui::Context,events:Vec<egui::Event>)->egui::FullOutput{
        ctx.run(egui::RawInput{screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(360.,1440.))),events,..Default::default()},|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{g.panel(ui,false,false);});
        })
    }
    fn at(output:&egui::FullOutput,label:&str)->Option<egui::Pos2> {
        output.shapes.iter().find_map(|s|match &s.shape{
            egui::Shape::Text(t) if t.galley.text()==label=>{
                let pos=t.visual_bounding_rect().center();
                s.clip_rect.contains(pos).then_some(pos)
            },
            _=>None,
        })
    }
    fn click(g:&mut Guide,ctx:&egui::Context,label:&str){
        let pos=at(&draw(g,ctx,vec![]), label).unwrap_or_else(||panic!("missing {label}"));
        for pressed in [true,false]{draw(g,ctx,vec![egui::Event::PointerMoved(pos),egui::Event::PointerButton{
            pos,button:egui::PointerButton::Primary,pressed,modifiers:Default::default()
        }]);}
    }
    #[test] fn native_png_action_reads_one_selection_and_cancels_without_touching_previous_choice(){
        let ctx=egui::Context::default();design::configure(&ctx);ctx.style_mut(|s|s.animation_time=0.);
        let mut g=Guide::default();
        click(&mut g,&ctx,"Проверить по своему снимку (PNG)");
        g.after="previous-pair.png".into();g.picks.push_back(None);
        click(&mut g,&ctx,"Открыть и разобрать PNG");
        assert!(g.picks.is_empty() && g.job.is_none() && g.result.is_none());assert_eq!(g.after,"previous-pair.png");
        g.picks.push_back(Some(PathBuf::from("ignore.txt")));
        click(&mut g,&ctx,"Открыть и разобрать PNG");
        assert!(g.picks.is_empty() && g.job.is_none());assert_eq!(g.result,Some(Err("Нужен игровой снимок в формате PNG.")));
        let selected=PathBuf::from("nonexistent-lap-ui-test.png");g.picks.push_back(Some(selected.clone()));
        click(&mut g,&ctx,"Открыть и разобрать PNG");assert_eq!(g.path,selected.to_str().unwrap());
        assert!(g.after.is_empty() && g.picks.is_empty());
        // Missing file / absent packaged OCR must fail closed, never use a
        // demo result or the previous pair for the new selection.
        let until=std::time::Instant::now()+std::time::Duration::from_secs(8);
        while g.job.is_some() && std::time::Instant::now()<until{g.poll();thread::sleep(std::time::Duration::from_millis(5));}
        assert!(matches!(g.result,Some(Err(_))) && g.pair_message.is_none());
    }
    #[test] fn late_png_answer_cannot_repopulate_another_guide_session(){
        let (tx,rx)=mpsc::channel();let mut g=Guide::default();g.path="old.png".into();g.after="later.png".into();
        g.job=Some(FileJob{rx,discard:false});g.reset();
        assert!(g.path.is_empty()&&g.after.is_empty());
        g.read_selection(PathBuf::from("new.png"));assert!(g.path.is_empty(),"bounded to one OCR job");
        tx.send(FileAnswer::Pair(Ok("old profile"))).unwrap();g.poll();
        assert!(g.job.is_none()&&g.pair_message.is_none()&&g.result.is_none());
    }

    // QA passes two independently hash-pinned, public gameplay PNGs (not
    // stored in this repository). Only the OS chooser's returned path is
    // supplied: widgets, worker, packaged OCR checks and the display remain real.
    #[test]
    #[ignore="requires explicit public replay PNGs and a verified local OCR distribution"]
    fn real_png_tutorial_picker_replay(){
        let src=|key| PathBuf::from(std::env::var_os(key).expect("missing explicit PNG replay path"));
        let positive=src("LAP_TEST_TUTORIAL_POSITIVE_PNG");
        let negative=src("LAP_TEST_TUTORIAL_NEGATIVE_PNG");
        assert!(positive.is_absolute() && negative.is_absolute() && positive!=negative);
        let ctx=egui::Context::default();design::configure(&ctx);ctx.style_mut(|s|s.animation_time=0.);
        let mut g=Guide::default();
        click(&mut g,&ctx,"Проверить по своему снимку (PNG)");
        click(&mut g,&ctx,"EN");
        // Positive with automatic detection, no user training or manual filter.
        for (index,path) in [positive,negative].into_iter().enumerate(){
            if index==1{
                click(&mut g,&ctx,Focus::Any.label());
                click(&mut g,&ctx,Focus::Tutorial.label());
                assert_eq!(g.focus,Focus::Tutorial);
                assert!(g.result.is_none());
            }
            g.picks.push_back(Some(path));
            click(&mut g,&ctx,"Открыть и разобрать PNG");
            let deadline=std::time::Instant::now()+std::time::Duration::from_secs(45);
            while g.job.is_some() && std::time::Instant::now()<deadline{g.poll();thread::sleep(std::time::Duration::from_millis(10));}
            assert!(g.job.is_none(),"OCR did not finish");
            let view=draw(&mut g,&ctx,vec![]);
            if index==0{
                let Some(Ok(Some(finding)))=g.result else{panic!("expected a recognized tutorial; result={:?}",g.result)};
                assert_eq!(finding.scene,"Обучение · таверна построена");
                assert!(finding.target.is_none() && finding.measurement.is_none());
                assert!(at(&view,"Выбранный снимок").is_some());
                assert!(at(&view,finding.scene).is_some());
                assert!(at(&view,finding.detail).is_some());
            }else{
                assert_eq!(g.result,Some(Ok(None)),"battle is not a tutorial completion");
                assert!(at(&view,"Шаг обучения не распознан").is_some());
                assert!(at(&view,"Обучение · таверна построена").is_none());
            }
        }
        g.reset();assert!(g.path.is_empty() && g.result.is_none());
    }
    #[test]
    #[ignore="requires explicit Russian gameplay replay PNG and verified RU OCR"]
    fn real_png_russian_tutorial_picker_replay(){
        let positive=PathBuf::from(std::env::var_os("LAP_TEST_TUTORIAL_RUS_PNG").expect("missing explicit PNG replay path"));
        assert!(positive.is_absolute());
        let ctx=egui::Context::default();design::configure(&ctx);ctx.style_mut(|s|s.animation_time=0.);
        let mut g=Guide::default();
        click(&mut g,&ctx,"Проверить по своему снимку (PNG)");
        assert_eq!(g.lang, Language::Russian);
        assert_eq!(g.focus, Focus::Any);
        g.picks.push_back(Some(positive));
        click(&mut g,&ctx,"Открыть и разобрать PNG");
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(45);
        while g.job.is_some() && std::time::Instant::now()<deadline{g.poll();thread::sleep(std::time::Duration::from_millis(10));}
        let Some(Ok(Some(finding)))=g.result else{panic!("expected a recognized RU tutorial; result={:?}",g.result)};
        assert_eq!(finding.scene,"Обучение · забрать лекарство");
        assert!(finding.target.is_none() && finding.measurement.is_none());
        let view=draw(&mut g,&ctx,vec![]);
        assert!(at(&view,"Выбранный снимок").is_some());
        assert!(at(&view,finding.scene).is_some());
        assert!(at(&view,finding.detail).is_some());
        g.reset();assert!(g.path.is_empty() && g.result.is_none());
    }
    #[test] fn tutorial_filter_unknown_is_not_a_completed_tutorial(){
        let mut g=Guide::default();let ctx=egui::Context::default();design::configure(&ctx);ctx.style_mut(|s|s.animation_time=0.);
        click(&mut g,&ctx,"Проверить по своему снимку (PNG)");
        click(&mut g,&ctx,Focus::Any.label());click(&mut g,&ctx,Focus::Tutorial.label());
        assert_eq!(g.focus,Focus::Tutorial);
        let initial=draw(&mut g,&ctx,vec![]);
        assert!(at(&initial,"Откройте кадр задания или подсказки. LAP покажет известный шаг, но не нажмёт за вас.").is_some());
        g.result=Some(Ok(None));
        let unknown=draw(&mut g,&ctx,vec![]);
        assert!(at(&unknown,"Шаг обучения не распознан").is_some());
        g.reset();assert!(g.focus==Focus::Any && g.result.is_none());
    }

}
