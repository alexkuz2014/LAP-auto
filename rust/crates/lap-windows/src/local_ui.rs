//! Local, token-free control surface for the typed SaaS facade. Inputs enter
//! explicit typed actions, never a generic command text or shell.
use crate::design::{self, Icon};
use eframe::egui;
use lap_local::{Category, LocalAction, PlannerAction, ReminderAction, TrackerAction};
#[path = "routine_ui.rs"]
mod routine_ui;
use routine_ui::RoutineUi;

#[path = "plan_transfer.rs"]
mod transfer;

pub enum LocalCommand { Execute(LocalAction), SetTracker(Option<String>) }
#[derive(Clone, Copy, PartialEq, Eq)]
enum Section { Tasks, Resources, Calculators, Reminders, Tracker, Journal, Transfer, Lab }
impl Section {
    const BASIC:[Self;5]=[Self::Tasks,Self::Resources,Self::Reminders,Self::Journal,Self::Transfer];
    #[cfg(test)] const ALL:[Self;8]=[Self::Tasks,Self::Resources,Self::Calculators,Self::Reminders,Self::Tracker,Self::Journal,Self::Transfer,Self::Lab];
    fn name(self)->&'static str{match self{Self::Tasks=>"Задачи",Self::Resources=>"Инвентарь",Self::Calculators=>"Калькуляторы",Self::Reminders=>"Напоминания",Self::Tracker=>"Tracker",Self::Journal=>"Журнал и сводка",Self::Transfer=>"Перенос профиля",Self::Lab=>"Лаборатория"}}
}
#[derive(Clone,Copy,PartialEq,Eq)]
enum Calculator{Time,Resources,Training,Events}
impl Calculator{fn name(self)->&'static str{match self{Self::Time=>"Время улучшения",Self::Resources=>"Накопление ресурсов",Self::Training=>"Обучение войск",Self::Events=>"Окна событий"}}}

pub struct LocalUi {
    event_times:[String;4],event_shared_score:bool,
    transfer: transfer::TransferUi,
    routine:RoutineUi,
    lab_open:bool,
    section:Section, category:Category, profile:String, task_label:String, task_minutes:String, task_id:String,
    resource:String, amount:String, delta:String, calculator:Calculator, a:String,b:String,c:String,
    reminder_category:Category, reminder_label:String, reminder_minutes:String, reminder_id:String,
    tracker_key:String, uid:String, server:String, tag:String,
    pub(crate) ready:bool, pub(crate) busy:bool, pub(crate) persistent:bool, pub(crate) tracker_enabled:bool,
    pub(crate) result:String,
}
impl Default for LocalUi {
    fn default()->Self{Self{event_times:Default::default(),event_shared_score:false,transfer:Default::default(),routine:RoutineUi::default(),lab_open:false,section:Section::Tasks,category:Category::Construction,profile:"default".into(),task_label:String::new(),task_minutes:"30".into(),task_id:String::new(),
        resource:"grain".into(),amount:"100".into(),delta:"+10".into(),calculator:Calculator::Time,a:"60".into(),b:"100".into(),c:"20".into(),
        reminder_category:Category::Shield,reminder_label:String::new(),reminder_minutes:"30".into(),reminder_id:String::new(),
        tracker_key:String::new(),uid:String::new(),server:String::new(),tag:String::new(),ready:false,busy:false,persistent:false,tracker_enabled:false,
        result:"Выберите любое локальное действие. Telegram и Android для планирования не нужны.".into()}}
}
fn numeric<T:std::str::FromStr>(raw:&str)->Option<T>{raw.trim().parse().ok()}
fn field(ui:&mut egui::Ui,label:&str,value:&mut String,hint:&str,limit:usize){
    design::muted(ui,label);
    ui.add(egui::TextEdit::singleline(value).hint_text(hint).char_limit(limit).desired_width(ui.available_width()));
}
fn category_name(c:Category)->&'static str{match c{
    Category::Construction=>"Строительство",Category::Research=>"Исследования",Category::Resources=>"Ресурсы",Category::Troops=>"Войска",
    Category::Heroes=>"Герои",Category::Equipment=>"Снаряжение",Category::Alliance=>"Альянс",Category::Events=>"События",
    Category::Caravans=>"Караваны",Category::Rewards=>"Награды",Category::Shield=>"Щит",Category::Reports=>"Отчёты",
}}
fn category(ui:&mut egui::Ui,id:&str,current:&mut Category){
    design::muted(ui,"Категория");
    egui::ComboBox::from_id_salt(id).width(ui.available_width()).selected_text(category_name(*current)).show_ui(ui,|ui| {
        for c in Category::ALL {ui.selectable_value(current,c,category_name(c));}
    });
}
fn buttons(ui:&mut egui::Ui,labels:&[&str])->Option<usize>{
    let mut clicked=None;
    let width=((ui.available_width()-ui.spacing().item_spacing.x*(labels.len().saturating_sub(1)) as f32)/labels.len().max(1) as f32).max(64.0);
    ui.horizontal(|ui|{for(index,label)in labels.iter().enumerate(){if ui.add_sized([width,36.0],egui::Button::new(*label)).clicked(){clicked=Some(index);}}});clicked
}
fn plan(action:PlannerAction)->LocalCommand{LocalCommand::Execute(LocalAction::Planner(action))}
fn remind(action:ReminderAction)->LocalCommand{LocalCommand::Execute(LocalAction::Reminders(action))}
fn tracker(action:TrackerAction)->LocalCommand{LocalCommand::Execute(LocalAction::Tracker(action))}

impl LocalUi {
    pub(crate) fn suspend_lab(&mut self){self.routine.suspend();}
    pub(crate) fn leave_plan(&mut self){self.suspend_lab(); self.transfer.clear();}
    pub fn draw(&mut self,ui:&mut egui::Ui, session:Option<&lap_local::LocalSaas>)->Option<LocalCommand>{
        design::section(ui,"Мой план","Задачи, запасы и напоминания. Без Android.");
        egui::ComboBox::from_id_salt("local-section").width(ui.available_width()).height(340.0).selected_text(self.section.name()).show_ui(ui,|ui|{for section in Section::BASIC{ui.selectable_value(&mut self.section,section,section.name());}});
        if self.section!=Section::Transfer { self.transfer.clear(); }
        if self.section==Section::Lab{
            self.routine.draw(ui);
            return None;
        }
        self.suspend_lab();
        let mut next=None;
        design::card(ui,|ui|{

            design::state_line(ui,"Хранение плана",if self.persistent{"На диске"}else{"В памяти"},design::VIOLET);
            if !self.persistent {
                design::muted(ui,"После выхода задачи, запасы и напоминания исчезнут. Задачи и запасы можно выгрузить в разделе «Перенос профиля».");
            }
            ui.collapsing("Сменить профиль",|ui|{
            design::muted(ui,"Локальный владелец и профили отделены от Telegram. Только один выбранный профиль можно связать по отдельному разрешению в Настройках.");
            ui.add_enabled_ui(self.ready&&!self.busy,|ui|{
                field(ui,"Псевдоним профиля",&mut self.profile,"default",24);
                if design::action(ui,"Выбрать профиль",Icon::Check,true,!self.profile.trim().is_empty()).clicked(){next=Some(plan(PlannerAction::SelectProfile{alias:self.profile.trim().into()}));}
                match buttons(ui,&["Профили","Текущий"]){Some(0)=>next=Some(plan(PlannerAction::Profiles)),Some(1)=>next=Some(plan(PlannerAction::CurrentProfile)),_=>{}}
            });
            });
        });
        design::card(ui,|ui|{
            ui.add_enabled_ui(self.ready&&!self.busy,|ui|{
                let selected=match self.section{
                    Section::Tasks=>self.tasks(ui),Section::Resources=>self.resources(ui),Section::Calculators=>self.calculators(ui),
                    Section::Reminders=>self.reminders(ui),Section::Tracker=>self.tracker(ui),Section::Journal=>self.journal(ui),Section::Transfer=>{self.transfer.draw(ui,session);None},Section::Lab=>unreachable!(),
                };
                if selected.is_some(){next=selected;}
            });
        });
        design::card(ui,|ui|{
            design::title(ui,if self.result.starts_with("Ошибка"){Icon::Alert}else{Icon::Check},"Локальный результат");
            if self.busy{ui.horizontal(|ui|{ui.spinner();design::muted(ui,"Выполняется один запрос…");});}
            ui.label(egui::RichText::new(&self.result).size(12.5).color(if self.result.starts_with("Ошибка"){design::ERROR}else{design::TEXT}));
            design::muted(ui,"Планирование и расчёты не выполняют действия в игре. Не вводите секреты в описания.");
        });
        next
    }
    /// Optional utilities live together in Settings. Closing the laboratory
    /// pauses any model immediately; no hidden catch-up action on return.
    pub(crate) fn draw_advanced(&mut self,ui:&mut egui::Ui)->Option<LocalCommand>{
        if ui.selectable_label(self.lab_open,"Лаборатория").clicked(){self.lab_open=!self.lab_open;}
        if self.lab_open{self.routine.draw(ui);}else{self.suspend_lab();}
        let mut next=None;
        ui.collapsing("Калькуляторы",|ui|{ui.add_enabled_ui(self.ready&&!self.busy,|ui|{next=self.calculators(ui);});if self.calculator!=Calculator::Events{design::muted(ui,&self.result);}});
        ui.collapsing("Tracker · только чтение",|ui|{ui.add_enabled_ui(self.ready&&!self.busy,|ui|{if let Some(cmd)=self.tracker(ui){next=Some(cmd);}});design::muted(ui,&self.result);});
        next
    }
    fn tasks(&mut self,ui:&mut egui::Ui)->Option<LocalCommand>{
        design::title(ui,Icon::Planner,"Задачи");
        let mut out=match buttons(ui,&["Все задачи","Сегодня"]){Some(0)=>Some(plan(PlannerAction::Tasks)),Some(1)=>Some(plan(PlannerAction::Today)),_=>None};
        category(ui,"task-category",&mut self.category);
        if design::action(ui,"Показать категорию",Icon::Search,false,true).clicked(){out=Some(plan(PlannerAction::Category{category:self.category}));}
        field(ui,"Описание",&mut self.task_label,"Например: улучшить лабораторию",180);
        field(ui,"Через сколько минут",&mut self.task_minutes,"30",6);
        let minutes=numeric::<u64>(&self.task_minutes);
        if design::action(ui,"Добавить задачу",Icon::Check,true,minutes.is_some()&&!self.task_label.trim().is_empty()).clicked(){if let Some(minutes)=minutes{out=Some(plan(PlannerAction::AddTask{category:self.category,minutes,label:self.task_label.clone()}));}}
        ui.separator();field(ui,"ID задачи",&mut self.task_id,"1",16);
        let id=numeric::<u64>(&self.task_id);
        ui.add_enabled_ui(id.is_some(),|ui|match buttons(ui,&["Выполнено","Отменить"]){Some(0)=>if let Some(id)=id{out=Some(plan(PlannerAction::TaskDone{id}));},Some(1)=>if let Some(id)=id{out=Some(plan(PlannerAction::TaskCancel{id}));},_=>{}});
        if design::action(ui,"Убрать закрытые задачи",Icon::Close,false,true).clicked(){out=Some(plan(PlannerAction::ArchiveTasks));}
        design::muted(ui,"Архив не удаляет открытые задачи. ID смотрите в списке задач.");out
    }
    fn resources(&mut self,ui:&mut egui::Ui)->Option<LocalCommand>{
        design::title(ui,Icon::Planner,"Ручной инвентарь");let mut out=None;
        if design::action(ui,"Показать остатки",Icon::Search,false,true).clicked(){out=Some(plan(PlannerAction::Resources));}
        field(ui,"Название ресурса",&mut self.resource,"grain",24);
        field(ui,"Текущий остаток",&mut self.amount,"100",16);
        let amount=numeric::<u64>(&self.amount);
        if design::action(ui,"Указать остаток",Icon::Check,true,amount.is_some()&&!self.resource.trim().is_empty()).clicked(){if let Some(amount)=amount{out=Some(plan(PlannerAction::ResourceSet{name:self.resource.trim().into(),amount}));}}
        field(ui,"Изменение (+ / −)",&mut self.delta,"+10",16);let delta=numeric::<i64>(&self.delta);
        if design::action(ui,"Применить изменение",Icon::Arrow,false,delta.is_some()&&!self.resource.trim().is_empty()).clicked(){if let Some(delta)=delta{out=Some(plan(PlannerAction::ResourceAdjust{name:self.resource.trim().into(),delta}));}}
        design::muted(ui,"Это введённые вами числа, не живые показатели игры.");out
    }
    fn calculators(&mut self,ui:&mut egui::Ui)->Option<LocalCommand>{
        design::title(ui,Icon::Planner,"Калькуляторы");
        egui::ComboBox::from_id_salt("local-calculator").width(ui.available_width()).selected_text(self.calculator.name()).show_ui(ui,|ui|for calc in [Calculator::Time,Calculator::Resources,Calculator::Training,Calculator::Events]{ui.selectable_value(&mut self.calculator,calc,calc.name());});
        match self.calculator {
            Calculator::Events=>{
                design::muted(ui,"Сверьте этапы на своём сервере. Все четыре числа — минуты от одного замера; для уже идущего этапа начало = 0.");
                let previous=self.event_times.clone();
                for (i,(label,hint)) in [("Дуэль альянсов: начало","Начало Дуэли"),("Дуэль альянсов: конец","Конец Дуэли"),("Битва на выживание: начало","Начало Битвы"),("Битва на выживание: конец","Конец Битвы")].into_iter().enumerate(){
                    field(ui,label,&mut self.event_times[i],hint,16);
                }
                if self.event_times!=previous {self.event_shared_score=false;}
                ui.checkbox(&mut self.event_shared_score,"Проверил: одно действие засчитывается в обоих этапах");
                let [a,b,c,d]=self.event_times.each_ref().map(|s|s.trim());
                let scoring=if self.event_shared_score{"both"}else{"?"};
                let msg=lap_planner::event_window::compare(&[a,b,c,d,scoring]).unwrap_or_else(String::from);
                design::notice(ui,"Сравнение окон",&msg,design::VIOLET);
                return None;
            }
            Calculator::Time=>{field(ui,"Базовое время, мин",&mut self.a,"60",16);field(ui,"Бонус скорости, %",&mut self.b,"100",16);}
            Calculator::Resources=>{field(ui,"Цель",&mut self.a,"200",16);field(ui,"Текущий остаток",&mut self.b,"50",16);field(ui,"Ресурсов в час",&mut self.c,"20",16);}
            Calculator::Training=>{field(ui,"Количество",&mut self.a,"100",16);field(ui,"Секунд на единицу",&mut self.b,"30",16);field(ui,"Число очередей",&mut self.c,"2",16);}
        }
        let action=match(self.calculator,numeric::<u64>(&self.a),numeric::<u64>(&self.b),numeric::<u64>(&self.c)){
            (Calculator::Time,Some(minutes),Some(bonus_percent),_)=>Some(PlannerAction::CalcTime{minutes,bonus_percent}),
            (Calculator::Resources,Some(target),Some(stock),Some(rate))=>Some(PlannerAction::CalcResources{target,stock,rate}),
            (Calculator::Training,Some(count),Some(seconds),Some(queues))=>Some(PlannerAction::CalcTrain{count,seconds,queues}),_=>None,
        };
        if design::action(ui,"Рассчитать",Icon::Arrow,true,action.is_some()).clicked(){action.map(plan)}else{None}
    }
    fn reminders(&mut self,ui:&mut egui::Ui)->Option<LocalCommand>{
        design::title(ui,Icon::Alert,"Локальные напоминания");
        design::muted(ui,"Список до выхода из LAP-auto. Нажмите «Наступившие» для проверки вручную. Фоновых уведомлений нет.");
        let mut out=match buttons(ui,&["Включить","Выключить"]){Some(0)=>Some(remind(ReminderAction::Enable)),Some(1)=>Some(remind(ReminderAction::Disable)),_=>None};
        match buttons(ui,&["Список","Наступившие"]){Some(0)=>out=Some(remind(ReminderAction::List)),Some(1)=>out=Some(remind(ReminderAction::Due)),_=>{}}
        category(ui,"reminder-category",&mut self.reminder_category);
        field(ui,"Описание",&mut self.reminder_label,"Продлить щит",180);field(ui,"Через минут",&mut self.reminder_minutes,"30",6);
        let minutes=numeric::<u64>(&self.reminder_minutes);
        if design::action(ui,"Добавить напоминание",Icon::Check,true,minutes.is_some()&&!self.reminder_label.trim().is_empty()).clicked(){if let Some(minutes)=minutes{out=Some(remind(ReminderAction::Add{category:self.reminder_category,minutes,label:self.reminder_label.clone()}));}}
        field(ui,"ID напоминания (отдельно от задач)",&mut self.reminder_id,"1",16);let id=numeric::<u64>(&self.reminder_id);
        ui.add_enabled_ui(id.is_some(),|ui|match buttons(ui,&["Подтвердить","Отменить"]){Some(0)=>if let Some(id)=id{out=Some(remind(ReminderAction::Acknowledge{id}));},Some(1)=>if let Some(id)=id{out=Some(remind(ReminderAction::Cancel{id}));},_=>{}});
        if design::action(ui,"Убрать закрытые",Icon::Close,false,true).clicked(){out=Some(remind(ReminderAction::Archive));}out
    }
    fn tracker(&mut self,ui:&mut egui::Ui)->Option<LocalCommand>{
        design::title(ui,Icon::Link,"Tracker · read-only");
        design::badge(ui,if self.tracker_enabled{"Включён локально"}else{"Выключен"},if self.tracker_enabled{design::ACCENT}else{design::MUTED});
        design::muted(ui,"Отдельная локальная настройка стороннего сервиса. Только ваши явные запросы игрока или альянса отправляются поставщику; без Telegram.");
        let mut out=None;
        if !self.tracker_enabled{
            design::muted(ui,"API-ключ вводится только здесь и не сохраняется.");
            ui.add(egui::TextEdit::singleline(&mut self.tracker_key).password(true).hint_text("API-ключ Tracker").desired_width(ui.available_width()));
            if design::action(ui,"Включить Tracker",Icon::Key,true,!self.tracker_key.trim().is_empty()).clicked(){out=Some(LocalCommand::SetTracker(Some(self.tracker_key.trim().into())));self.tracker_key.clear();}
        }else if design::action(ui,"Отключить Tracker",Icon::Close,false,true).clicked(){out=Some(LocalCommand::SetTracker(None));}
        if design::action(ui,"Проверить локальный статус",Icon::Check,false,true).clicked(){out=Some(tracker(TrackerAction::Status));}
        field(ui,"UID игрока",&mut self.uid,"12345",20);let uid=numeric::<u64>(&self.uid);
        if design::action(ui,"Запрос игрока",Icon::Search,true,self.tracker_enabled&&uid.is_some()).clicked(){if let Some(uid)=uid{out=Some(tracker(TrackerAction::Player{uid}));}}
        field(ui,"Номер сервера",&mut self.server,"1",10);field(ui,"Тег альянса",&mut self.tag,"TAG",32);let server=numeric::<u32>(&self.server);
        if design::action(ui,"Запрос альянса",Icon::Search,true,self.tracker_enabled&&server.is_some()&&!self.tag.trim().is_empty()).clicked(){if let Some(server)=server{out=Some(tracker(TrackerAction::Alliance{server,tag:self.tag.trim().into()}));}}
        design::muted(ui,"Данные могут запаздывать; лимиты клиента и поставщика различаются.");out
    }
    fn journal(&mut self,ui:&mut egui::Ui)->Option<LocalCommand>{
        design::title(ui,Icon::Planner,"Журнал и сводка");let mut out=None;
        if design::action(ui,"Сводка профиля",Icon::Overview,true,true).clicked(){out=Some(plan(PlannerAction::Report));}
        if design::action(ui,"Журнал действий",Icon::Check,false,true).clicked(){out=Some(plan(PlannerAction::Audit));}
        if design::action(ui,"Все возможности",Icon::Overview,false,true).clicked(){out=Some(plan(PlannerAction::Help));}
        out
    }
}

#[cfg(test)]
mod tests{
    use super::*;

    // Exercise the same native app entry point and real controls the user uses.
    fn app_frame(app:&mut crate::LapApp,ctx:&egui::Context,t:f64,events:Vec<egui::Event>)->egui::FullOutput{
        ctx.run(egui::RawInput{screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(360.,800.))),time:Some(t),events,..Default::default()},|ctx|{
            let (available,used)=app.render(ctx);
            assert!(used<=available+4.0,"lab UI overflow {used}>{available}");
        })
    }
    fn position(out:&egui::FullOutput,label:&str)->Option<egui::Pos2>{
        fn points(shape:&egui::Shape,label:&str,clip:egui::Rect,out:&mut Vec<egui::Pos2>){
            match shape{
                egui::Shape::Text(t) if t.galley.text()==label=>{
                    let p=t.visual_bounding_rect().center();
                    if clip.contains(p){out.push(p);}
                }
                egui::Shape::Vec(shapes)=>for shape in shapes{points(shape,label,clip,out);},
                _=>{}
            }
        }
        let mut candidates=Vec::new();
        for clipped in &out.shapes{points(&clipped.shape,label,clipped.clip_rect,&mut candidates);}
        if matches!(label,"Главная"|"План"){candidates.into_iter().max_by(|a,b|a.y.total_cmp(&b.y))}
        else{candidates.into_iter().min_by(|a,b|a.y.total_cmp(&b.y))}
    }
    fn click(app:&mut crate::LapApp,ctx:&egui::Context,t:&mut f64,label:&str){
        *t+=0.02;
        let mut page=app_frame(app,ctx,*t,vec![]);
        for delta in [-180.,180.] {for _ in 0..8 {
            if position(&page,label).is_some(){break;}
            *t+=0.02;app_frame(app,ctx,*t,vec![egui::Event::PointerMoved(egui::pos2(185.,500.)),egui::Event::MouseWheel{unit:egui::MouseWheelUnit::Point,delta:egui::vec2(0.,delta),modifiers:Default::default()}]);
            *t+=0.02;page=app_frame(app,ctx,*t,vec![]);
        }}
        let pos=position(&page,label).unwrap_or_else(||{
            let labels=page.shapes.iter().filter_map(|s|if let egui::Shape::Text(t)=&s.shape{Some((t.galley.text(),t.visual_bounding_rect().center(),s.clip_rect))}else{None}).collect::<Vec<_>>();
            panic!("missing visible control {label:?}; labels {labels:?}");
        });
        for pressed in [true,false]{
            *t+=0.02;
            app_frame(app,ctx,*t,vec![egui::Event::PointerMoved(pos),egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:Default::default()}]);
        }
    }
    fn advance(app:&mut crate::LapApp,ctx:&egui::Context,t:&mut f64){
        *t+=0.60;
        app_frame(app,ctx,*t,vec![]);
    }

    #[test]
    fn native_event_calculator_uses_one_observation_and_no_account(){
        let mut app=crate::LapApp::new();let ctx=egui::Context::default();design::configure(&ctx);
        ctx.style_mut(|s|s.animation_time=0.);
        app.local_ui.ready=true;
        let mut t=0.;
        for label in ["Настройки","Дополнительные инструменты","Калькуляторы","Время улучшения","Окна событий"]{
            click(&mut app,&ctx,&mut t,label);
        }
        for (hint,n) in [("Начало Дуэли","0"),("Конец Дуэли","90"),("Начало Битвы","60"),("Конец Битвы","120")]{
            click(&mut app,&ctx,&mut t,hint);
            t+=0.1;app_frame(&mut app,&ctx,t,vec![egui::Event::Text(n.into())]);
        }
        let label="Проверил: одно действие засчитывается в обоих этапах";
        click(&mut app,&ctx,&mut t,label);
        assert!(app.local_ui.event_shared_score);
        // Scroll to the actual answer, not an earlier preview or a backend-only assertion.
        click(&mut app,&ctx,&mut t,"Общее окно: с +60 до +90 мин от замера (30 мин). По вашей отметке одно действие подходит обоим этапам. Начисление не проверено.");
        click(&mut app,&ctx,&mut t,"90");
        t+=0.1;app_frame(&mut app,&ctx,t,vec![egui::Event::Text("0".into())]);
        assert!(!app.local_ui.event_shared_score,"new observation needs fresh scoring confirmation");
        assert!(app.token.is_empty() && app.runtime.is_none());
    }
    #[test]
    fn native_plan_transfer_clicks_export_restart_preview_then_restore(){
        use lap_local::{LocalAction::Planner,PlannerAction::*};
        // Only the OS picker result is replaced: exercise the native screen,
        // actual copy I/O, preview, confirm and independent new app sessions.
        let dir=tempfile::tempdir().unwrap();
        let path=dir.path().join("first.lapplan");
        fn open_transfer(app:&mut crate::LapApp,ctx:&egui::Context,t:&mut f64){
            click(app,ctx,t,"План");
            click(app,ctx,t,"Задачи");
            click(app,ctx,t,"Перенос профиля");
        }
        let child=std::process::Command::new(std::env::current_exe().unwrap())
            .current_dir(dir.path())
            .args(["--exact","local_ui::tests::native_plan_export_child_fixture","--ignored"])
            .env("LAP_TEST_PLAN_EXPORT_CHILD","1").output().unwrap();
        assert!(child.status.success(),"{}",String::from_utf8_lossy(&child.stdout));
        let original=std::fs::read(&path).unwrap();
        let exported=std::str::from_utf8(&original).unwrap();
        assert!(exported.contains("Synthetic one") && !exported.contains("Synthetic two"));
        let mut b=crate::LapApp::new();let c=egui::Context::default();design::configure(&c);let mut t=0.;
        open_transfer(&mut b,&c,&mut t);
        b.local_ui.transfer.picks.push_back(Some(path.clone()));
        click(&mut b,&c,&mut t,"Открыть файл для проверки");
        let has_alpha=|b:&crate::LapApp|b.local_session.as_ref().unwrap().local_profile_aliases().unwrap().iter().any(|a|a=="alpha");
        assert!(!has_alpha(&b));
        click(&mut b,&c,&mut t,"Отменить импорт");assert!(!has_alpha(&b));
        b.local_ui.transfer.picks.push_back(Some(path.clone()));click(&mut b,&c,&mut t,"Открыть файл для проверки");
        // Confirmation uses the previewed data, not a file re-read.
        std::fs::write(&path,b"invalid").unwrap();
        click(&mut b,&c,&mut t,"Создать и выбрать новый профиль");assert!(has_alpha(&b));
        let local=b.local_session.as_ref().unwrap();
        assert_eq!(local.execute_at(Planner(CurrentProfile),102).unwrap(),"Активный профиль: alpha");
        assert!(local.execute_at(Planner(Resources),102).unwrap().contains("grain: 77"));
        assert!(local.execute_at(Planner(Tasks),102).unwrap().contains("Synthetic one"));
        b.local_ui.transfer.picks.push_back(Some(path.clone()));click(&mut b,&c,&mut t,"Открыть файл для проверки");
        assert_eq!(std::fs::read(&path).unwrap(),b"invalid");
        assert!(b.local_session.as_ref().unwrap().execute_at(Planner(Resources),103).unwrap().contains("grain: 77"));
    }
    #[test]
    #[ignore="subprocess fixture: writes only a new synthetic file in an isolated test directory"]
    fn native_plan_export_child_fixture(){
        use lap_local::{LocalAction::Planner,PlannerAction::*};
        if std::env::var("LAP_TEST_PLAN_EXPORT_CHILD").as_deref()!=Ok("1"){return;}
        let path=std::env::current_dir().unwrap().join("first.lapplan");
        assert!(!path.exists(),"refuse to overwrite an existing fixture");
        let mut a=crate::LapApp::new();let c=egui::Context::default();design::configure(&c);let mut t=0.;
        let run=|cmd|a.local_session.as_ref().unwrap().execute_at(Planner(cmd),100).unwrap();
        run(SelectProfile{alias:"alpha".into()});
        run(AddTask{category:lap_local::Category::Construction,minutes:5,label:"Synthetic one".into()});
        run(ResourceSet{name:"grain".into(),amount:77});
        run(SelectProfile{alias:"beta".into()});
        run(AddTask{category:lap_local::Category::Heroes,minutes:8,label:"Synthetic two".into()});
        run(SelectProfile{alias:"alpha".into()});
        click(&mut a,&c,&mut t,"План"); click(&mut a,&c,&mut t,"Задачи"); click(&mut a,&c,&mut t,"Перенос профиля");
        a.local_ui.transfer.picks.push_back(None);
        click(&mut a,&c,&mut t,"Выгрузить активный профиль");
        assert!(!path.exists());
        a.local_ui.transfer.picks.push_back(Some(path.clone()));
        click(&mut a,&c,&mut t,"Выгрузить активный профиль");
        let file=std::fs::read(&path).unwrap();
        let text=std::str::from_utf8(&file).unwrap();assert!(text.contains("Synthetic one")&&!text.contains("Synthetic two"));
        // Existing destination is never replaced.
        a.local_session.as_ref().unwrap().execute_at(Planner(ResourceSet{name:"grain".into(),amount:3}),101).unwrap();
        a.local_ui.transfer.picks.push_back(Some(path.clone()));
        click(&mut a,&c,&mut t,"Выгрузить активный профиль");
        assert_eq!(std::fs::read(&path).unwrap(),file);
        drop(a);
    }
    #[test]
    fn native_device_tab_runs_three_city_stocks_without_an_account_or_emulator(){
        let mut app=crate::LapApp::new();let ctx=egui::Context::default();design::configure(&ctx);
        let mut t=0.;
        click(&mut app,&ctx,&mut t,"Настройки");
        click(&mut app,&ctx,&mut t,"Дополнительные инструменты");
        assert!(app.guide.demo_message.is_none());
        click(&mut app,&ctx,&mut t,"Город · стенд");
        advance(&mut app,&ctx,&mut t);
        click(&mut app,&ctx,&mut t,"Стенд: собрать три ресурса");
        assert!(app.guide.demo_message.is_some());
        let resources=app.guide.demo_message.clone().unwrap();
        for r in ["Зерно","Древесина","Травы"]{assert!(resources.contains(r),"{r}");}
        // The extra Expedition section changes the size of this scrolling panel.
        // Pull the earlier action row back into view just like a user on a compact screen.
        t+=0.1;
        app_frame(&mut app,&ctx,t,vec![egui::Event::PointerMoved(egui::pos2(185.,500.)),
            egui::Event::MouseWheel{unit:egui::MouseWheelUnit::Point,delta:egui::vec2(0.,420.),modifiers:Default::default()}]);
        for _ in 0..6{t+=0.08;app_frame(&mut app,&ctx,t,vec![]);}
        click(&mut app,&ctx,&mut t,"Стенд: продукция мастерских");
        let workshop=app.guide.demo_message.as_deref().unwrap();
        for r in ["Противоядие","Ткань","Камни снаряжения"]{assert!(workshop.contains(r),"{r}");}
        // A shorter or longer receipt can anchor the scroll pane at the new
        // result. A user scrolls back to the action row on a phone-sized screen.
        t+=0.1;
        app_frame(&mut app,&ctx,t,vec![egui::Event::PointerMoved(egui::pos2(185.,500.)),
            egui::Event::MouseWheel{unit:egui::MouseWheelUnit::Point,delta:egui::vec2(0.,420.),modifiers:Default::default()}]);
        for _ in 0..6{t+=0.08;app_frame(&mut app,&ctx,t,vec![]);}
        click(&mut app,&ctx,&mut t,"Стенд: получить награду");
        assert!(app.guide.demo_message.is_some() && app.guide.demo_message.as_deref()!=Some(resources.as_str()));
        assert!(app.runtime.is_none() && app.privacy.mode()==crate::IDLE && app.bot_state==crate::BotState::Stopped);
        click(&mut app,&ctx,&mut t,"Главная");
        assert!(app.guide.demo_message.is_none());
    }
    #[test]
    fn native_lab_path_auto_runs_pauses_stops_and_requires_new_consent(){
        use lap_routines::{Stage,Status,Screen};
        let mut app=crate::LapApp::new();let ctx=egui::Context::default();design::configure(&ctx);
        let mut t=0.0;
        click(&mut app,&ctx,&mut t,"Настройки");
        click(&mut app,&ctx,&mut t,"Дополнительные инструменты");
        click(&mut app,&ctx,&mut t,"Лаборатория");
        assert!(app.local_ui.lab_open);
        // Initial go button must not produce a runner or an action without the grant.
        click(&mut app,&ctx,&mut t,"Запустить сценарий");
        assert_eq!(app.local_ui.routine.status(),None);
        click(&mut app,&ctx,&mut t,"Разрешаю действия в учебной панели");
        click(&mut app,&ctx,&mut t,"Запустить сценарий");
        assert_eq!(app.local_ui.routine.status(),Some(Status::Running(Stage::Open)));
        advance(&mut app,&ctx,&mut t);
        assert_eq!(app.local_ui.routine.actions(),1);
        click(&mut app,&ctx,&mut t,"Пауза");
        for _ in 0..3{advance(&mut app,&ctx,&mut t);}
        assert_eq!(app.local_ui.routine.actions(),1);
        assert_eq!(app.local_ui.routine.status(),Some(Status::Paused(Stage::VerifyOpen)));
        click(&mut app,&ctx,&mut t,"Продолжить сценарий");
        // Leaving Plan never causes a catch-up action on return.
        click(&mut app,&ctx,&mut t,"Главная");
        assert!(app.tab==crate::Tab::Overview);
        for _ in 0..3{advance(&mut app,&ctx,&mut t);}
        click(&mut app,&ctx,&mut t,"Настройки");
        assert!(app.tab==crate::Tab::Settings);
        assert_eq!(app.local_ui.routine.status(),Some(Status::Paused(Stage::VerifyOpen)));
        assert_eq!(app.local_ui.routine.actions(),1);
        click(&mut app,&ctx,&mut t,"Продолжить сценарий");
        t+=0.60;
        let mut hidden=egui::RawInput{screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(360.,800.))),time:Some(t),..Default::default()};
        hidden.viewports.get_mut(&egui::ViewportId::ROOT).unwrap().minimized=Some(true);
        let _=ctx.run(hidden,|ctx|{app.render(ctx);});
        assert_eq!(app.local_ui.routine.status(),Some(Status::Paused(Stage::VerifyOpen)));
        assert_eq!(app.local_ui.routine.actions(),1);
        click(&mut app,&ctx,&mut t,"Продолжить сценарий");
        for _ in 0..3{advance(&mut app,&ctx,&mut t);}
        assert_eq!(app.local_ui.routine.status(),Some(Status::Completed));
        assert_eq!(app.local_ui.routine.actions(),2);
        // A second job requires a fresh opt-in. The old result is not reset.
        click(&mut app,&ctx,&mut t,"Запустить сценарий");
        assert_eq!(app.local_ui.routine.status(),Some(Status::Completed));
        click(&mut app,&ctx,&mut t,"Только наблюдение");
        advance(&mut app,&ctx,&mut t);
        assert_eq!(app.local_ui.routine.status(),Some(Status::Observed(Screen::Open)));
        assert_eq!(app.local_ui.routine.actions(),0);
        click(&mut app,&ctx,&mut t,"Разрешаю действия в учебной панели");
        click(&mut app,&ctx,&mut t,"Запустить сценарий");
        advance(&mut app,&ctx,&mut t);
        click(&mut app,&ctx,&mut t,"Отменить сценарий");
        for _ in 0..4{advance(&mut app,&ctx,&mut t);}
        assert_eq!(app.local_ui.routine.status(),Some(Status::Cancelled));
        assert_eq!(app.local_ui.routine.actions(),1);
        assert!(app.runtime.is_none()&&app.token.is_empty());
    }
    #[test]
    fn native_lab_stops_after_unverified_action_without_duplicate(){
        use lap_routines::{Failure,Status};
        let mut app=crate::LapApp::new();let ctx=egui::Context::default();design::configure(&ctx);
        let mut t=0.0;
        click(&mut app,&ctx,&mut t,"Настройки");
        click(&mut app,&ctx,&mut t,"Дополнительные инструменты");
        click(&mut app,&ctx,&mut t,"Лаборатория");
        click(&mut app,&ctx,&mut t,"Тестовые сценарии");
        // Disclosure animation settles before choosing an option.
        advance(&mut app,&ctx,&mut t);
        click(&mut app,&ctx,&mut t,"Обычный запуск");
        click(&mut app,&ctx,&mut t,"Изменение не произошло");
        click(&mut app,&ctx,&mut t,"Разрешаю действия в учебной панели");
        click(&mut app,&ctx,&mut t,"Запустить сценарий");
        for _ in 0..5{advance(&mut app,&ctx,&mut t);}
        assert_eq!(app.local_ui.routine.status(),Some(Status::Failed(Failure::VerificationTimeout)));
        assert_eq!(app.local_ui.routine.actions(),1);
        assert!(app.token.is_empty()&&app.runtime.is_none());
    }
    #[test]
    fn all_local_forms_fit_phone_width_without_worker_or_token(){
        let ctx=egui::Context::default();design::configure(&ctx);
        let mut local=LocalUi::default();local.ready=true;
        for section in Section::ALL{
            local.section=section;
            let mut used=(0.0_f32,0.0_f32);
            let output=ctx.run(egui::RawInput{screen_rect:Some(egui::Rect::from_min_size(egui::pos2(0.,0.),egui::vec2(360.,800.))),..Default::default()},|ctx|{
                egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(egui::Margin::same(14))).show(ctx,|ui|{
                    egui::ScrollArea::vertical().auto_shrink([false,false]).show(ui,|ui|{
                        let available=ui.available_width();ui.set_min_width(available);
                        assert!(local.draw(ui,None).is_none());used=(available,ui.min_rect().width());
                    });
                });
            });
            assert!(!output.shapes.is_empty());assert!(used.0.is_finite()&&used.1<=used.0+4.0,"{} overflows: {:?}",section.name(),used);
        }
    }
}
