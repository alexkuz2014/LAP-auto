//! Explicit Windows multi-session setup. The GUI cannot manufacture a trusted
//! backend or live binding; the production constructor must inject one after
//! verifying the real factory. Planning is read-only and always available.
use crate::{design::{self,Icon},instance_selector::{InstanceCard,InstanceIntent,InstanceOperation,InstanceSelector,OwnerSnapshot,ViewportTicket},PreviewPixels,pixel_at};
use eframe::egui;
#[path="multi_telegram.rs"]
mod group;
#[path="multi_capacity.rs"]
mod capacity;
#[path="multi_inspect.rs"]
mod inspect;
use lap_field_guide::reader::Language;
use lap_core::ControlKey;
use lap_multi_config::{plan_multi_config,BudgetConfig,HostAssessment,HostCapacity,InstanceSpec,MultiConfig,MultiPlan,MultiSummary,RegistryInput,CONFIG_VERSION};
use lap_provision::{estimate_managed_avds,plan_managed_avds,probe_managed_disk,provision_managed_avds_with_disk_fallback,ManagedDiskSpace,ManagedAvdAction,ManagedAvdInstance,ManagedAvdPlan,ManagedAvdSpec,ProvisionConfig,ProvisionEvent,ProvisionedRuntime};
use lap_session_registry::{InstanceId,InstanceStatus,OwnerId,RegistryLimits,SessionRegistry};
use std::{collections::BTreeSet,sync::{Arc,Mutex,atomic::{AtomicBool,Ordering},mpsc::{self,Sender,Receiver}},thread::{self,JoinHandle}};

/// Must be supplied by the actual owned-process/authenticated backend adapter.
/// Constructing a registry must not start any emulator. No fake production
/// factory, implicit AVD selection, or attachment to an existing process.
pub type RegistryBuilder=Arc<dyn Fn(RegistryInput,&[ManagedAvdInstance])->Result<Arc<SessionRegistry>,String>+Send+Sync>;
#[cfg(feature="multi-runtime")]
pub fn production_builder()->Option<RegistryBuilder>{
    Some(Arc::new(|input,batch|{
        let emulator_path=batch.first().ok_or("Нет подготовленных AVD.")?.runtime.emulator_path.clone();
        if batch.iter().any(|row|row.runtime.emulator_path!=emulator_path){return Err("SDK для AVD различается.".into());}
        let factory=lap_emulator::ManagedEmulatorFactory{emulator_path,headless:true};
        SessionRegistry::new(input.limits,input.instances,&factory).map(Arc::new).map_err(msg)
    }))
}
#[cfg(not(feature="multi-runtime"))]
pub fn production_builder()->Option<RegistryBuilder>{None}
#[derive(Clone)]
struct PreparedRow { id:String,instance:ManagedAvdInstance }
struct Prepared { summary:MultiSummary,rows:Vec<PreparedRow> }
#[derive(Clone)]
enum Manual { Frame,Inspect(Language),Tap(u32,u32),Swipe(u32,u32,u32,u32),Key(ControlKey) }
enum Work {
    Plan(Vec<ManagedAvdSpec>),
    Provision{expected:ManagedAvdPlan,manual_host:capacity::Manual,manual_disk:Option<u64>,licenses:bool,cancel:Arc<AtomicBool>},
    Approve(Vec<String>),
    Instance(InstanceIntent,u64),
    Manual(ViewportTicket,Manual),
    Telegram(group::Intent),
    #[cfg(test)] FixtureRegistry(Arc<SessionRegistry>,RegistryLimits),
    StopAll,Release,Shutdown,
}
enum Event {
    Plan(Result<(ManagedAvdPlan,ManagedDiskSpace,capacity::Measured),String>),
    Progress(ProvisionEvent),
    Prepared(Result<Prepared,String>),
    Registry{snapshot:Option<OwnerSnapshot>,message:String},
    Preview{snapshot:OwnerSnapshot,target:InstanceId,ok:bool,generation:u64},
    StoppedAll{snapshot:Option<OwnerSnapshot>,message:String},
    Frame(ViewportTicket,Result<PreviewPixels,String>),
    Hint(ViewportTicket,inspect::ResultHint),
    Manual(ViewportTicket,bool),
    Released(bool,String),
    Telegram(group::State),
}
fn msg<T:std::fmt::Display>(error:T)->String{error.to_string().chars().filter(|c|!c.is_control()).take(350).collect()}
fn local_owner()->OwnerId{OwnerId::new(1).expect("fixed local-only owner")}
fn config_for(instances:&[ManagedAvdInstance],host:HostCapacity)->Result<(MultiPlan,Prepared),String>{
    let rows:Vec<_>=instances.iter().enumerate().map(|(i,instance)|PreparedRow{id:format!("device-{}",i+1),instance:instance.clone()}).collect();
    let spec=rows.iter().map(|row|InstanceSpec{id:row.id.clone(),avd_name:row.instance.runtime.avd_name.clone(),writable_avd_dir:row.instance.writable_avd_dir.clone(),memory_mb:row.instance.memory_mb,cpu_cores:row.instance.cpu_cores,expected_grpc_port:None}).collect::<Vec<_>>();
    let budget=BudgetConfig{ram_mib:spec.iter().map(|s|s.memory_mb).sum(),cpu_millicores:spec.iter().map(|s|u32::from(s.cpu_cores)*1000).sum()};
    let plan=plan_multi_config(MultiConfig{version:CONFIG_VERSION,budget,instances:spec},host).map_err(msg)?;
    let view=Prepared{summary:plan.summary().clone(),rows};Ok((plan,view))
}
fn snapshot(registry:&SessionRegistry,limits:RegistryLimits,seq:&mut u64)->OwnerSnapshot {
    *seq=seq.wrapping_add(1);let owner=local_owner();
    let instances=registry.list_owned(owner).into_iter().map(|summary|{
        let status=registry.status(owner,Some(summary.id.as_str())).ok();InstanceCard{summary,status}
    }).collect();
    OwnerSnapshot{request_id:*seq,instances,selected:registry.selected(owner).ok().flatten(),reserved:registry.reserved_for_owner(owner).ok(),limit:limits.budget}
}
fn confirmed_stopped(registry:&SessionRegistry)->bool{
    let owner=local_owner();registry.list_owned(owner).iter().all(|row|registry.status(owner,Some(row.id.as_str()))==Ok(InstanceStatus::Stopped))
}
fn stop_owned(registry:&SessionRegistry)->bool{
    let owner=local_owner();for row in registry.list_owned(owner){
        if registry.status(owner,Some(row.id.as_str()))!=Ok(InstanceStatus::Stopped){let _=registry.stop(owner,Some(row.id.as_str()));}
    }confirmed_stopped(registry)
}
fn permit(gate:&Mutex<Option<ViewportTicket>>,ticket:&ViewportTicket)->bool{gate.lock().map(|v|v.as_ref()==Some(ticket)).unwrap_or(false)}
fn worker(rx:Receiver<Work>,tx:Sender<Event>,builder:Option<RegistryBuilder>,gate:Arc<Mutex<Option<ViewportTicket>>>,runner:Option<group::Runner>,reader:inspect::Reader) {
    let mut inspection=inspect::Slot::default();
    let mut prepared:Option<(Vec<ManagedAvdInstance>,MultiPlan)>=None;
    let mut active:Option<(Arc<SessionRegistry>,RegistryLimits)>=None;
    let mut seq=0_u64; let mut telegram=group::Group::default();
    loop {
      if let Some(state)=telegram.reap(){let _=tx.send(Event::Telegram(state));}
      // No timer exists to service without an experimental group receiver. In
      // particular an ordinary single Android sign-in needs no group wakeups.
      // Commands (including Shutdown) wake recv immediately in either case.
      let work = if telegram.has_receiver() {
          match rx.recv_timeout(std::time::Duration::from_millis(100)) {
              Ok(work) => work,
              Err(mpsc::RecvTimeoutError::Timeout) => continue,
              Err(mpsc::RecvTimeoutError::Disconnected) => break,
          }
      } else {
          match rx.recv() { Ok(work) => work, Err(_) => break }
      };
      match work{
        Work::Shutdown=>{let _=telegram.stop();if let Some((registry,_))=&active{let _=stop_owned(registry);}break;}
        #[cfg(test)] Work::FixtureRegistry(r,limits)=>{let view=snapshot(&r,limits,&mut seq);active=Some((r,limits));let _=tx.send(Event::Registry{snapshot:Some(view),message:"fixture".into()});}
        Work::Telegram(intent)=>{
            let state=match intent {
                group::Intent::Start(request)=>match &active {Some((registry,_))=>telegram.start(runner.as_ref(),registry.clone(),local_owner(),request,gate.lock().is_ok_and(|g|g.is_none())),None=>telegram.state("Сначала подключите реестр AVD.")},
                group::Intent::Revoke(id)=>telegram.revoke(&id),
                group::Intent::Stop=>telegram.stop(),
            };let _=tx.send(Event::Telegram(state));
        }
        Work::Plan(specs)=>{
            let result=if active.is_some(){Err("Сначала завершите текущую группу AVD.".into())}else{ProvisionConfig::managed().map_err(msg).and_then(|config|{let disk=probe_managed_disk(&config).map_err(msg)?;let plan=plan_managed_avds(&config,&specs).map_err(msg)?;Ok((plan,disk,capacity::probe()))})};
            let _=tx.send(Event::Plan(result));
        }
        Work::Provision{expected,manual_host,manual_disk,licenses,cancel}=>{
            let result=(||->Result<Prepared,String>{
                if active.is_some()||builder.is_none(){return Err("Нет проверенного многосеансового backend; загрузка не начата.".into());}
                let mut config=ProvisionConfig::managed().map_err(msg)?;config.review_licenses=licenses;
                let specs=expected.entries.iter().map(|row|row.spec.clone()).collect::<Vec<_>>();
                if !(2..=5).contains(&specs.len()){return Err("Нужно выбрать 2–5 AVD.".into());}
                let actual=plan_managed_avds(&config,&specs).map_err(msg)?;
                if actual!=expected{return Err("План изменился на диске. Повторите проверку, ничего не запущено.".into());}
                let disk_now=probe_managed_disk(&config).map_err(msg)?;
                let host=capacity::probe().capacity(manual_host,disk_now.available_gib.or(manual_disk))
                    .ok_or("Не удалось повторно проверить ОЗУ/CPU. Повторите проверку плана.")?;
                if !capacity::fits(&host,actual.estimate){return Err("Ресурсов ПК недостаточно для суммарного бюджета группы; подготовка не начата.".into());}
                let batch=provision_managed_avds_with_disk_fallback(&config,&specs,&cancel,manual_disk,|event|{let _=tx.send(Event::Progress(event));}).map_err(msg)?;
                if cancel.load(Ordering::Acquire){return Err("Подготовка отменена. Созданные AVD сохранены.".into());}
                let (plan,view)=config_for(&batch,host)?;prepared=Some((batch,plan));Ok(view)
            })();
            let _=tx.send(Event::Prepared(result));
        }
        Work::Approve(approved)=>{
            let result=(||->Result<(),String>{
                if active.is_some(){return Err("Реестр уже подключён.".into());}
                let build=builder.as_ref().ok_or("Нет проверенного многосеансового backend.")?;
                let (batch,plan)=prepared.as_ref().ok_or("Подготовьте и проверьте отдельные AVD.")?;
                let input=plan.approve(local_owner(),&approved).map_err(msg)?;let limits=input.limits;
                let registry=build(input,batch).map_err(|_|"Не удалось подтвердить независимый backend. AVD не запускаются.".to_owned())?;
                // The trusted constructor must initialize stopped instances only.
                if registry.list_owned(local_owner()).len()!=approved.len()||!registry.list_owned(local_owner()).iter().all(|row|approved.iter().any(|id|id==row.id.as_str()))||!confirmed_stopped(&registry){return Err("Не подтверждено исходное состояние всех экземпляров. Управление заблокировано.".into());}
                active=Some((registry,limits));Ok(())
            })();
            let view=active.as_ref().map(|(r,l)|snapshot(r,*l,&mut seq));
            let _=tx.send(Event::Registry{snapshot:view,message:result.map_or_else(|e|e,|_|"Реестр подготовлен. Выберите и запустите конкретный AVD вручную.".into())});
        }
        Work::Instance(intent,generation)=>{
            let Some((registry,limits))=&active else {let _=tx.send(Event::Registry{snapshot:None,message:"Нет проверенного реестра.".into()});continue;};
            let owner=local_owner();let id=intent.target.as_str();
            if intent.operation==InstanceOperation::OpenPrivatePreview{
                let private=telegram.private(&intent.target);
                let _=tx.send(Event::Telegram(telegram.state(if private {"Этот AVD приватный."}else{"Отзыв доступа не подтверждён."})));
                let ok=private&&registry.selected(owner).ok().flatten().as_ref()==Some(&intent.target)&&registry.status(owner,Some(id))==Ok(InstanceStatus::Running(lap_session_registry::Readiness::Ready));
                let _=tx.send(Event::Preview{snapshot:snapshot(registry,*limits,&mut seq),target:intent.target,ok,generation});continue;
            }
            let result=match intent.operation{
                InstanceOperation::Select=>registry.select(owner,id),
                InstanceOperation::RefreshStatus=>registry.status(owner,Some(id)).map(|_|()),
                InstanceOperation::Start=>registry.start(owner,Some(id)),
                InstanceOperation::Stop=>{
                    let private=telegram.private(&intent.target);let _=tx.send(Event::Telegram(telegram.state("Доступ к останавливаемому AVD отозван.")));
                    if private{registry.stop(owner,Some(id))}else{Err(lap_session_registry::RegistryError::StateUnavailable)}
                },
                InstanceOperation::OpenPrivatePreview=>unreachable!(),
            };
            let _=tx.send(Event::Registry{snapshot:Some(snapshot(registry,*limits,&mut seq)),message:result.map_or_else(msg,|_|"Операция завершена; показан проверенный статус.".into())});
        }
        Work::Manual(ticket,action)=>{
            let owner=local_owner();let id=ticket.target.as_str();
            let registry=active.as_ref().map(|(r,_)|r).filter(|r|permit(&gate,&ticket)&&r.selected(owner).ok().flatten().as_ref()==Some(&ticket.target));
            match action {
                Manual::Frame=>{
                    let result=registry.ok_or_else(||"Приватный просмотр закрыт.".into()).and_then(|r|r.screenshot(owner,Some(id)).map_err(msg)).and_then(|frame|PreviewPixels::decode(frame).map_err(msg));
                    if permit(&gate,&ticket){let _=tx.send(Event::Frame(ticket,result));}else{let _=tx.send(Event::Manual(ticket,false));}
                }
                Manual::Inspect(lang)=>{
                    if !inspection.available(){
                        let _=tx.send(Event::Hint(ticket,Err("Предыдущий разбор завершается. Повторите через несколько секунд.")));continue;
                    }
                    // Capture through the selected registry's explicit owner+ID;
                    // a vanished session is never replaced with a default.
                    let px=registry.and_then(|r|r.screenshot(owner,Some(id)).ok())
                        .and_then(|frame|PreviewPixels::decode(frame).ok());
                    if !permit(&gate,&ticket){continue;}
                    match px {
                        Some(px)=>inspection.start(ticket,lang,px,gate.clone(),tx.clone(),reader.clone()),
                        None=>{let _=tx.send(Event::Hint(ticket,Err("Нет подтверждённого кадра выбранного AVD.")));}
                    }
                }
                Manual::Tap(x,y)=>{let ok=registry.is_some_and(|r|r.tap(owner,Some(id),x,y).is_ok());let _=tx.send(Event::Manual(ticket,ok));}
                Manual::Swipe(x1,y1,x2,y2)=>{let ok=registry.is_some_and(|r|r.swipe(owner,Some(id),x1,y1,x2,y2,400).is_ok());let _=tx.send(Event::Manual(ticket,ok));}
                Manual::Key(key)=>{let ok=registry.is_some_and(|r|r.key(owner,Some(id),key).is_ok());let _=tx.send(Event::Manual(ticket,ok));}
            }
        }
        Work::StopAll=>{
            let _=tx.send(Event::Telegram(telegram.stop()));
            let ok=active.as_ref().map_or(true,|(r,_)|stop_owned(r));let view=active.as_ref().map(|(r,l)|snapshot(r,*l,&mut seq));
            let _=tx.send(Event::StoppedAll{snapshot:view,message:if ok{"Все принадлежащие приложению сеансы остановлены."}else{"Не все остановки подтверждены; безопасный реестр сохранён."}.into()});
        }
        Work::Release=>{
            let _=tx.send(Event::Telegram(telegram.stop()));
            let ok=active.as_ref().map_or(true,|(r,_)|confirmed_stopped(r));if ok{active=None;}
            let _=tx.send(Event::Released(ok,if ok{"Реестр закрыт. Можно снова использовать одиночный режим."}else{"Не все сеансы остановлены; реестр остаётся активным."}.into()));
        }
    }}
}

struct Display {texture:egui::TextureHandle,width:u32,height:u32}
pub struct MultiUi {
    available:bool,tx:Sender<Work>,rx:Receiver<Event>,join:Option<JoinHandle<()>>,
    specs:Vec<ManagedAvdSpec>,host_ram:String,host_cpu:String,host_disk:String,
    plan:Option<ManagedAvdPlan>,measured:capacity::Measured,disk:Option<ManagedDiskSpace>,prepared:Option<Prepared>,approved:BTreeSet<String>,
    license:bool,provision_consent:bool,registry_consent:bool,
    cancel:Option<Arc<AtomicBool>>,busy:bool,mutating:bool,stopping:bool,registry_active:bool,
    selector:InstanceSelector,preview_generation:u64,gate:Arc<Mutex<Option<ViewportTicket>>>,display:Option<Display>,drag_start:Option<(u32,u32)>,manual_busy:bool,
    hint:Option<(ViewportTicket,inspect::ResultHint)>,game_lang:Language,
    stage:String,status:String,login_request:Option<ProvisionedRuntime>,
    telegram:group::Panel, telegram_busy:bool, telegram_stop:Option<Arc<AtomicBool>>,
}
fn default_spec(i:usize)->ManagedAvdSpec{ManagedAvdSpec{name:format!("LAP_Session_{}",i+1),memory_mb:3072,cpu_cores:2}}
fn optional<T:std::str::FromStr>(raw:&str)->Result<Option<T>,()> {let raw=raw.trim();if raw.is_empty(){Ok(None)}else{raw.parse().map(Some).map_err(|_|())}}
impl MultiUi {
    pub fn new(builder:Option<RegistryBuilder>)->Self{Self::with_runner(builder,group::production_runner())}
    fn with_runner(builder:Option<RegistryBuilder>,runner:Option<group::Runner>)->Self{
        Self::with_reader(builder,runner,inspect::game_reader())
    }
    fn with_reader(builder:Option<RegistryBuilder>,runner:Option<group::Runner>,reader:inspect::Reader)->Self{
        let telegram_available=runner.is_some();let available=builder.is_some();let (tx,work_rx)=mpsc::channel();let(event_tx,rx)=mpsc::channel();let gate=Arc::new(Mutex::new(None));let worker_gate=gate.clone();
        let join=thread::spawn(move||worker(work_rx,event_tx,builder,worker_gate,runner,reader));
        Self{available,tx,rx,join:Some(join),specs:vec![default_spec(0),default_spec(1)],host_ram:String::new(),host_cpu:String::new(),host_disk:String::new(),plan:None,measured:capacity::Measured::default(),disk:None,prepared:None,approved:BTreeSet::new(),license:false,provision_consent:false,registry_consent:false,cancel:None,busy:false,mutating:false,stopping:false,registry_active:false,selector:InstanceSelector::default(),preview_generation:0,gate,display:None,drag_start:None,manual_busy:false,hint:None,game_lang:Language::Russian,stage:String::new(),status:"Проверьте план независимых AVD. Ничего не запущено.".into(),login_request:None,telegram:group::Panel::new(telegram_available),telegram_busy:false,telegram_stop:None}
    }
    pub fn owns_registry(&self)->bool{self.registry_active}
    pub fn telegram_pending_or_running(&self)->bool{self.telegram_busy||self.telegram.running()}
    pub fn blocks_single(&self)->bool{self.registry_active||self.mutating||self.stopping}
    pub fn take_login_request(&mut self)->Option<ProvisionedRuntime>{self.login_request.take()}
    pub fn close_preview(&mut self){self.preview_generation=self.preview_generation.wrapping_add(1);self.selector.close_preview();if let Ok(mut gate)=self.gate.lock(){*gate=None;}self.display=None;self.hint=None;self.drag_start=None;self.manual_busy=false;}
    pub fn cancel(&mut self){if let Some(cancel)=&self.cancel{cancel.store(true,Ordering::Release);}}
    fn request_telegram_stop(&self){if let Some(stop)=&self.telegram_stop{stop.store(true,Ordering::Release);}}
    pub fn stop_all(&mut self){self.request_telegram_stop();self.close_preview();self.cancel();if (self.registry_active||self.mutating)&&!self.stopping{self.stopping=true;let _=self.tx.send(Work::StopAll);}}
    fn post(&mut self,work:Work,mutating:bool){if self.busy||self.stopping{return;}if self.tx.send(work).is_ok(){self.busy=true;self.mutating=mutating;}else{self.status="Многосеансовый рабочий поток недоступен.".into();}}
    fn manual_host(&self)->Option<capacity::Manual>{self.measured.fallback(&self.host_ram,&self.host_cpu)}
    fn host(&self)->Option<HostCapacity>{
        self.measured.capacity(self.manual_host()?,self.disk.as_ref().and_then(|d| d.available_gib).or(self.manual_disk().ok()?))
    }
    fn manual_disk(&self)->Result<Option<u64>,()> {
        if self.disk.as_ref().is_some_and(|d|d.available_gib.is_none()){optional(&self.host_disk)}else{Ok(None)}
    }
    fn invalidate_plan(&mut self){self.plan=None;self.measured=Default::default();self.host_ram.clear();self.host_cpu.clear();self.disk=None;self.host_disk.clear();self.license=false;self.provision_consent=false;}
    pub fn drain(&mut self,ctx:&egui::Context){while let Ok(event)=self.rx.try_recv(){match event{
        Event::Plan(result)=>{self.busy=false;self.mutating=false;self.invalidate_plan();match result{Ok((plan,disk,measured))=>{self.plan=Some(plan);self.measured=measured;self.disk=Some(disk);self.status="План проверен. Проверьте имена, ресурсы и лицензии.".into();},Err(error)=>self.status=error}}
        Event::Progress(event)=>{self.stage=event.stage.into();self.status=msg(event.message);}
        Event::Prepared(result)=>{self.busy=false;self.mutating=false;self.cancel=None;self.stage.clear();self.provision_consent=false;self.license=false;
            match result{Ok(prepared)=>{self.prepared=Some(prepared);self.approved.clear();self.registry_consent=false;self.status="Отдельные AVD подготовлены. Подтвердите ровно эти экземпляры; при необходимости войдите в каждый отдельно.".into();},Err(error)=>{self.invalidate_plan();self.status=error;}}}
        Event::Registry{snapshot,message}=>{
            self.busy=false;self.mutating=false;self.status=message;
            if let Some(snapshot)=snapshot{self.registry_active=true;self.selector.apply_snapshot(snapshot);}
            if self.selector.preview_ticket().is_none(){self.display=None;self.hint=None;self.drag_start=None;if let Ok(mut gate)=self.gate.lock(){*gate=None;}}
        }
        Event::StoppedAll{snapshot,message}=>{
            self.busy=false;self.mutating=false;self.stopping=false;self.status=message;self.close_preview();
            if let Some(snapshot)=snapshot{self.registry_active=true;self.selector.apply_snapshot(snapshot);}
        }
        Event::Preview{snapshot,target,ok,generation}=>{self.busy=false;self.mutating=false;self.selector.apply_snapshot(snapshot);
            if ok&&!self.stopping&&generation==self.preview_generation{if let Some(ticket)=self.selector.accept_preview(&target,true){if let Ok(mut gate)=self.gate.lock(){*gate=Some(ticket);}self.status="Приватный экран выбран. Обновите кадр вручную.".into();}}else{self.status="Готовность конкретного сеанса не подтверждена.".into();}}
        Event::Frame(ticket,result)=>{if self.selector.accepts_frame(&ticket)&&permit(&self.gate,&ticket){self.manual_busy=false;match result{
            Ok(frame)=>{let image=egui::ColorImage::from_rgba_unmultiplied([frame.width as usize,frame.height as usize],&frame.rgba);self.display=Some(Display{texture:ctx.load_texture("multi-manual-preview",image,egui::TextureOptions::LINEAR),width:frame.width,height:frame.height});self.status="Получен один приватный кадр.".into();},Err(error)=>{self.display=None;self.status=error;}
        }}}
        Event::Hint(ticket,result)=>{if self.selector.accepts_frame(&ticket)&&permit(&self.gate,&ticket){
            self.manual_busy=false;self.hint=Some((ticket,result));self.status="Локальный разбор завершён.".into();
        }}
        Event::Manual(ticket,ok)=>{if self.selector.accepts_frame(&ticket){self.manual_busy=false;self.status=if ok{"Действие выполнено. Обновите кадр вручную."}else{"Действие не подтверждено; проверьте сеанс."}.into();}}
        Event::Released(ok,message)=>{self.busy=false;self.mutating=false;self.status=message;if ok{self.registry_active=false;self.selector.clear_registry();self.approved.clear();self.registry_consent=false;self.telegram.reset();self.telegram_busy=false;self.telegram_stop=None;}}
        Event::Telegram(state)=>{self.telegram.apply(state);self.telegram_busy=false;}
    }}}
    fn manual(&mut self,action:Manual){
        if self.manual_busy||self.busy||self.stopping||self.telegram_busy{return;}
        let Some(ticket)=self.selector.preview_ticket().cloned()else{return;};if !permit(&self.gate,&ticket){return;}
        self.display=None;self.hint=None;self.drag_start=None;if self.tx.send(Work::Manual(ticket,action)).is_ok(){self.manual_busy=true;}
    }
    fn preview(&mut self,ui:&mut egui::Ui,ctx:&egui::Context){
        let Some(ticket)=self.selector.preview_ticket().cloned()else{return;};
        design::card(ui,|ui|{
            design::title(ui,Icon::Eye,"Приватный экран");design::badge(ui,ticket.target.as_str(),design::ACCENT);
            design::muted(ui,"Один конкретный проверенный AVD. Кадры не передаются в Telegram. Для паролей и кодов используйте официальное видимое Android-окно.");
            ui.horizontal(|ui|{
                if design::icon_button(ui,Icon::Close,"Закрыть",true).clicked(){self.close_preview();}
                if design::icon_button(ui,Icon::Refresh,"Кадр",!self.manual_busy).clicked(){self.manual(Manual::Frame);}
                if design::icon_button(ui,Icon::Back,"Назад",!self.manual_busy).clicked(){self.manual(Manual::Key(ControlKey::Back));}
                if design::icon_button(ui,Icon::Home,"Домой",!self.manual_busy).clicked(){self.manual(Manual::Key(ControlKey::Home));}
                if self.manual_busy{ui.spinner();}
            });
            ui.add_enabled_ui(!self.manual_busy,|ui|{
                ui.horizontal(|ui|{
                    design::muted(ui,"Язык игры");
                    for (lang,label) in [(Language::Russian,"RU"),(Language::English,"EN")] {
                        if ui.selectable_value(&mut self.game_lang,lang,label).changed(){self.hint=None;}
                    }
                });
            });
            if design::action(ui,"Распознать экран",Icon::Search,false,!self.manual_busy).clicked(){
                self.manual(Manual::Inspect(self.game_lang));
            }
            design::muted(ui,"Один свежий игровой кадр выбранного AVD. Только подсказка, без нажатий и отправки в Telegram.");
            if let Some((origin,result))=&self.hint {
                if origin==&ticket {
                    match result{
                        Ok(Some(hint))=>{ui.strong(hint.scene);design::muted(ui,hint.detail);},
                        Ok(None)=>design::muted(ui,"Экран не распознан. Шаг или его завершение не подтверждены."),
                        Err(error)=>design::muted(ui,*error),
                    }
                }
            }
            if let Some(frame)=&self.display{
                let (w,h,texture)=(frame.width,frame.height,frame.texture.clone());
                design::muted(ui,format!("{w} × {h} px · ручной клик или свайп"));
                ui.vertical_centered(|ui|{
                    let scale=(ui.available_width()/w as f32).min((ctx.screen_rect().height()-300.0).clamp(200.0,480.0)/h as f32).min(1.0).max(0.01);
                    let response=ui.add(egui::Image::new((texture.id(),egui::vec2(w as f32*scale,h as f32*scale))).sense(egui::Sense::click_and_drag()));
                    if response.drag_started(){self.drag_start=ui.input(|i|i.pointer.press_origin()).or_else(||response.interact_pointer_pos()).filter(|p|response.rect.contains(*p)).map(|p|pixel_at(response.rect,p,w,h));}
                    if response.drag_stopped(){let start=self.drag_start.take();let end=response.interact_pointer_pos().or_else(||ui.input(|i|i.pointer.latest_pos())).map(|p|pixel_at(response.rect,p,w,h));if let (Some((x1,y1)),Some((x2,y2)))=(start,end){if (x1,y1)!=(x2,y2){self.manual(Manual::Swipe(x1,y1,x2,y2));}}}
                    else if response.clicked(){if let Some(pos)=response.interact_pointer_pos().filter(|p|response.rect.contains(*p)){let(x,y)=pixel_at(response.rect,pos,w,h);self.manual(Manual::Tap(x,y));}}
                });
            }else if design::action(ui,"Получить один кадр",Icon::Refresh,true,!self.manual_busy).clicked(){self.manual(Manual::Frame);}
        });
    }
    pub fn draw(&mut self,ui:&mut egui::Ui,ctx:&egui::Context,can_mutate:bool){
        design::section(ui,"Несколько AVD","2–5 независимых Android-сеансов без копирования данных аккаунта.");
        if !self.available{design::card(ui,|ui|{design::title(ui,Icon::Shield,"Планирование доступно");design::muted(ui,"Рабочий backend нескольких сеансов ещё не подключён. Подготовка и управление заблокированы; настоящие процессы не запускаются.");});}
        if !can_mutate&&!self.registry_active{design::muted(ui,"Для подготовки группы остановите одиночный Android и Telegram.");}
        if self.registry_active {
            if self.selector.preview_ticket().is_some(){self.preview(ui,ctx);}else if let Some(intent)=self.selector.draw(ui,can_mutate){
                if !self.busy&&!self.stopping&&!self.telegram_busy{self.close_preview();self.selector.begin_intent(intent.clone());self.post(Work::Instance(intent,self.preview_generation),true);}
            }
            let rows=self.selector.telegram_rows();
            if self.selector.preview_ticket().is_none(){
                let can_change=can_mutate&&!self.busy&&!self.stopping&&!self.telegram_busy;
                if let Some(intent)=self.telegram.draw(ui,&rows,can_change){
                    match &intent {group::Intent::Start(request)=>self.telegram_stop=Some(request.stop.clone()),group::Intent::Stop=>self.request_telegram_stop(),_=>{}}
                    if self.tx.send(Work::Telegram(intent)).is_ok(){self.telegram_busy=true;}else{self.request_telegram_stop();}
                }
            }
            design::card(ui,|ui|{
                if design::action(ui,"Остановить все принадлежащие AVD",Icon::Stop,false,!self.stopping).clicked(){self.stop_all();}
                if design::action(ui,"Закрыть реестр",Icon::Close,false,!self.busy&&!self.stopping&&!self.telegram_busy).clicked(){self.request_telegram_stop();self.close_preview();self.post(Work::Release,true);}
                design::muted(ui,"Одиночный Android и его Telegram недоступны, пока реестр активен.");
            });
        }else if self.prepared.is_some(){
            design::card(ui,|ui|{
                design::title(ui,Icon::Check,"Проверенные регистрации AVD");
                let prepared=self.prepared.as_ref().unwrap();
                design::muted(ui,format!("{} AVD · {} MiB RAM · {} vCPU",prepared.rows.len(),prepared.summary.requested_guest_ram_mib,prepared.summary.requested_guest_cpu_millicores/1000));
                for row in &prepared.rows {
                    ui.separator();ui.label(egui::RichText::new(format!("{} · {}",row.id,row.instance.runtime.avd_name)).strong());
                    design::muted(ui,format!("{} MiB RAM / {} vCPU",row.instance.memory_mb,row.instance.cpu_cores));
                    let mut selected=self.approved.contains(&row.id);
                    if ui.checkbox(&mut selected,"Подтвердить этот AVD").changed(){if selected{self.approved.insert(row.id.clone());}else{self.approved.remove(&row.id);}self.registry_consent=false;}
                    if design::action(ui,"Подготовить отдельный Google-вход",Icon::Shield,false,can_mutate&&!self.busy).clicked(){self.login_request=Some(row.instance.runtime.clone());}
                }
                design::muted(ui,"Для входа выберите профиль, затем запустите официальное видимое Android-окно в одиночном режиме. После входа остановите его и вернитесь сюда. Пароли не вводятся в LAP-auto.");
                let host_ok=prepared.summary.host_assessment!=HostAssessment::InsufficientForConfiguredBudget;
                let all=self.approved.len()==prepared.rows.len();
                if all{ui.checkbox(&mut self.registry_consent,"Разрешаю подготовить реестр именно этих отдельных AVD. Это не запускает сеансы автоматически.");}
                if design::action(ui,"Подключить реестр",Icon::Link,true,all&&self.registry_consent&&self.available&&can_mutate&&!self.busy&&host_ok).clicked(){self.post(Work::Approve(self.approved.iter().cloned().collect()),true);}
            });
        }else{
            design::card(ui,|ui|{
                design::title(ui,Icon::Device,"Количество и ресурсы");
                let before=self.specs.clone();
                ui.add_enabled_ui(!self.busy,|ui|{
                    let mut count=self.specs.len();egui::ComboBox::from_id_salt("multi-count").width(ui.available_width()).selected_text(format!("{count} AVD")).show_ui(ui,|ui|for n in 2..=5{ui.selectable_value(&mut count,n,format!("{n} AVD"));});
                    while self.specs.len()<count{self.specs.push(default_spec(self.specs.len()));}self.specs.truncate(count);
                    for (i,spec) in self.specs.iter_mut().enumerate(){ui.separator();ui.push_id(i,|ui|{
                        design::muted(ui,format!("AVD {} · уникальное имя",i+1));ui.add(egui::TextEdit::singleline(&mut spec.name).char_limit(64).desired_width(ui.available_width()));
                        ui.add(egui::Slider::new(&mut spec.memory_mb,3072..=8192).step_by(256.0).text("MiB RAM"));ui.add(egui::Slider::new(&mut spec.cpu_cores,1..=4).text("vCPU"));
                    });}
                });
                if before!=self.specs{self.invalidate_plan();}
                match estimate_managed_avds(&self.specs){Ok(estimate)=>{
                    design::badge(ui,&format!("{} MiB · {} vCPU",estimate.guest_ram_mb,estimate.guest_cpu_cores),design::ACCENT);
                    design::muted(ui,format!("Рекомендуемый хост: {} MiB RAM, {} логических CPU, ~{} GiB на диске Android (12 на каждый AVD + 10 общих).",estimate.recommended_host_ram_mb,estimate.recommended_host_logical_cores,estimate.estimated_free_disk_gib));
                    design::muted(ui,"Это оценка, не гарантия скорости или совместимости. SDK и образ общие; writable AVD отдельные.");
                },Err(error)=>design::muted(ui,msg(error))}
                if design::action(ui,"Проверить план AVD",Icon::Search,true,!self.busy&&estimate_managed_avds(&self.specs).is_ok()).clicked(){self.post(Work::Plan(self.specs.clone()),false);}
            });
            if let Some(plan)=self.plan.clone(){
                design::card(ui,|ui|{
                    design::title(ui,Icon::Check,"План подготовки");
                    let fresh=!plan.sdk_ready||plan.entries.iter().any(|e|matches!(e.action,ManagedAvdAction::CreateFresh));
                    let measured=self.measured;
                    if let Some((total,available))=measured.ram {
                        design::muted(ui,format!("Весь ПК: {available} MiB ОЗУ доступно из {total} MiB."));
                        if available<plan.estimate.guest_ram_mb {
                            design::muted(ui,"Сейчас доступно меньше ОЗУ, чем запрошено всеми AVD. Перед одновременным запуском освободите память или уменьшите группу.");
                        }
                    }else{
                        design::muted(ui,"ОЗУ ПК не измерено. Укажите общий объём физической памяти.");
                        if ui.add_enabled(!self.busy,egui::TextEdit::singleline(&mut self.host_ram).hint_text("ОЗУ ПК, MiB · вручную").char_limit(10).desired_width(ui.available_width())).changed(){self.provision_consent=false;}
                    }
                    if let Some(cpu)=measured.logical_cpu {
                        design::muted(ui,format!("Доступно LAP логических CPU: {cpu}. Это не процент загрузки."));
                    }else{
                        design::muted(ui,"Не удалось измерить число логических CPU, доступных LAP.");
                        if ui.add_enabled(!self.busy,egui::TextEdit::singleline(&mut self.host_cpu).hint_text("Логические CPU · вручную").char_limit(10).desired_width(ui.available_width())).changed(){self.provision_consent=false;}
                    }
                    if let Some(disk)=&self.disk {
                        if let Some(gib)=disk.available_gib {
                            design::muted(ui,format!("Свободно на диске Android ({}): {} GiB. Повторно проверим перед подготовкой.",disk.volume,gib));
                        }else if fresh {
                            design::muted(ui,format!("Диск Android ({}): не удалось измерить свободное место. Проверьте том %LOCALAPPDATA% и введите свободные GiB.",disk.volume));
                            if ui.add_enabled(!self.busy,egui::TextEdit::singleline(&mut self.host_disk).hint_text("Свободно, GiB · вручную").char_limit(10).desired_width(ui.available_width())).changed(){self.provision_consent=false;}
                        }else {design::muted(ui,"Свободное место не измерено; выбраны уже подготовленные AVD.");}
                    }
                    let mut conflict=false;
                    for row in &plan.entries{
                        ui.label(egui::RichText::new(&row.spec.name).strong());match &row.action{
                            ManagedAvdAction::ReuseExisting(_)=>design::muted(ui,"Повторное использование точной существующей регистрации."),
                            ManagedAvdAction::CreateFresh=>design::muted(ui,"Создать отдельный чистый AVD."),
                            ManagedAvdAction::BlockedConflict=>{conflict=true;ui.label(egui::RichText::new("Конфликт. Ничего не перезаписывается.").color(design::ERROR));}
                        }
                    }
                    if plan.needs_java_bootstrap{design::muted(ui,"При необходимости официальный Corretto OpenJDK 17 будет загружен локально.");}
                    ui.add_enabled_ui(!self.busy,|ui|{
                        if plan.requires_license_review{ui.hyperlink_to("Условия лицензии Android SDK","https://developer.android.com/studio/#command-tools");ui.checkbox(&mut self.license,"Я прочитал и принимаю условия загрузки SDK, дополнительные лицензии проверю в официальной консоли.");}
                        ui.checkbox(&mut self.provision_consent,"Подтверждаю подготовку именно этих независимых AVD и необходимые локальные загрузки. Существующие данные не стираются.");
                    });
                    let host=self.host();let enough=host.is_some_and(|h|capacity::fits(&h,plan.estimate)&&(!fresh||h.free_disk_gib.is_some_and(|d|d>=u64::from(plan.estimate.estimated_free_disk_gib))));
                    if !enough{design::muted(ui,"Бюджет группы не подтверждён: проверьте ОЗУ, число CPU и место на диске Android.");}
                    let ready=!conflict&&enough&&(!plan.requires_license_review||self.license)&&self.provision_consent&&self.available&&can_mutate&&!self.busy;
                    if design::action(ui,"Подготовить отдельные AVD",Icon::Download,true,ready).clicked(){if let Some(manual_host)=self.manual_host(){let cancel=Arc::new(AtomicBool::new(false));self.cancel=Some(cancel.clone());self.post(Work::Provision{expected:plan,manual_host,manual_disk:self.manual_disk().ok().flatten(),licenses:self.license,cancel},true);}}
                });
            }
        }
        design::card(ui,|ui|{
            design::title(ui,Icon::Shield,"Состояние");if self.busy||self.stopping{ui.spinner();}if !self.stage.is_empty(){design::badge(ui,&self.stage,design::ACCENT);}
            design::muted(ui,&self.status);
            if self.cancel.is_some(){if design::action(ui,"Отменить подготовку",Icon::Close,false,true).clicked(){self.cancel();}}
        });
    }
}
impl Drop for MultiUi {fn drop(&mut self){self.request_telegram_stop();self.close_preview();self.cancel();let _=self.tx.send(Work::Shutdown);if let Some(join)=self.join.take(){let _=join.join();}}}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn production_factory_is_only_available_under_explicit_build_feature(){assert_eq!(production_builder().is_some(),cfg!(feature="multi-runtime"));}
    #[test]fn no_factory_never_can_provision_or_control(){
        let ui=MultiUi::new(None);assert!(!ui.available&&!ui.registry_active&&!ui.blocks_single());assert_eq!(ui.specs.len(),2);
        let estimate=estimate_managed_avds(&ui.specs).unwrap();
        // Even a direct worker request cannot install when the trusted factory is absent.
        let expected=ManagedAvdPlan{entries:vec![],sdk_ready:false,requires_license_review:true,needs_java_bootstrap:true,estimate};
        ui.tx.send(Work::Provision{expected,manual_host:Default::default(),manual_disk:None,licenses:true,cancel:Arc::new(AtomicBool::new(false))}).unwrap();
        assert!(matches!(ui.rx.recv_timeout(std::time::Duration::from_secs(2)),Ok(Event::Prepared(Err(error))) if error.contains("backend")));
    }
    #[test]fn local_preview_ticket_gate_exact(){let a=ViewportTicket{target:InstanceId::parse("device-1").unwrap(),epoch:1};let b=ViewportTicket{target:InstanceId::parse("device-2").unwrap(),epoch:1};let gate=Mutex::new(Some(a.clone()));assert!(permit(&gate,&a));assert!(!permit(&gate,&b));*gate.lock().unwrap()=None;assert!(!permit(&gate,&a));}
    #[test]
    fn actual_multi_setup_buttons_check_target_capacity_and_never_promote_a_sample_to_manual() {
        let mut panel=MultiUi::new(None);
        let (fake_tx,requests)=mpsc::channel();panel.tx=fake_tx;
        panel.join.take().unwrap().join().unwrap(); // no SDK, network or real directories
        let (responses,events)=mpsc::channel();panel.rx=events;panel.available=true;
        let ctx=egui::Context::default();design::configure(&ctx);ctx.style_mut(|s|s.animation_time=0.);
        let frame=|p:&mut MultiUi,events|ctx.run(egui::RawInput{
            screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(414.,1800.))),events,..Default::default()
        },|ctx|{egui::CentralPanel::default().show(ctx,|u|p.draw(u,ctx,true));});
        let click=|p:&mut MultiUi,label:&str|{
            let at=frame(p,vec![]).shapes.iter().find_map(|s|match &s.shape{
                egui::Shape::Text(t) if t.galley.text()==label=>Some(t.visual_bounding_rect().center()), _=>None,
            }).unwrap_or_else(||panic!("missing control {label}"));
            for pressed in [true,false]{frame(p,vec![egui::Event::PointerMoved(at),
                egui::Event::PointerButton{pos:at,button:egui::PointerButton::Primary,pressed,modifiers:Default::default()}]);}
        };
        let request_plan=|p:&mut MultiUi, measured:Option<u64>, pc:capacity::Measured|{
            click(p,"Проверить план AVD");
            let Work::Plan(specs)=requests.try_recv().unwrap()else{panic!("not a plan")};
            let estimate=estimate_managed_avds(&specs).unwrap();
            let entries=specs.into_iter().map(|spec|lap_provision::ManagedAvdPlanEntry{spec,action:ManagedAvdAction::CreateFresh}).collect();
            responses.send(Event::Plan(Ok((ManagedAvdPlan{entries,estimate,sdk_ready:true,requires_license_review:false,needs_java_bootstrap:false},
                ManagedDiskSpace{volume:"D:".into(),available_gib:measured},pc)))).unwrap();
            p.drain(&ctx);
        };
        let pc=capacity::Measured{ram:Some((32768,16384)),logical_cpu:Some(8)};
        request_plan(&mut panel,Some(12),pc);panel.provision_consent=true;
        panel.host_disk="999".into(); // a stale manual value cannot bypass a real low-space result
        click(&mut panel,"Подготовить отдельные AVD");assert!(requests.try_recv().is_err());
        request_plan(&mut panel,None,pc);panel.provision_consent=true;
        click(&mut panel,"Подготовить отдельные AVD");assert!(requests.try_recv().is_err());
        panel.host_disk="38".into();
        click(&mut panel,"Подготовить отдельные AVD");
        assert!(matches!(requests.try_recv(),Ok(Work::Provision{manual_disk:Some(38),..})));
        panel.busy=false;panel.mutating=false;
        request_plan(&mut panel,Some(45),pc);panel.provision_consent=true;
        click(&mut panel,"Подготовить отдельные AVD");
        assert!(matches!(requests.try_recv(),Ok(Work::Provision{manual_disk:None,manual_host,..}) if manual_host==Default::default()));
        panel.busy=false;panel.mutating=false;
        for weak in [capacity::Measured{ram:Some((4096,2048)),..pc},capacity::Measured{logical_cpu:Some(2),..pc}] {
            request_plan(&mut panel,Some(45),weak);panel.provision_consent=true;
            panel.host_ram="99999".into();panel.host_cpu="99".into();
            click(&mut panel,"Подготовить отдельные AVD");assert!(requests.try_recv().is_err());
        }
        request_plan(&mut panel,Some(45),capacity::Measured{ram:Some((32768,256)),logical_cpu:None});
        panel.provision_consent=true;click(&mut panel,"Подготовить отдельные AVD");assert!(requests.try_recv().is_err());
        panel.host_cpu="8".into();panel.provision_consent=true;
        let low_headroom=frame(&mut panel,vec![]).shapes.iter().any(|s|matches!(&s.shape,egui::Shape::Text(t) if t.galley.text().contains("Сейчас доступно меньше ОЗУ")));
        assert!(low_headroom); // available memory is a warning, not installed capacity
        click(&mut panel,"Подготовить отдельные AVD");
        assert!(matches!(requests.try_recv(),Ok(Work::Provision{manual_host,..}) if capacity::Measured{logical_cpu:None,..pc}.capacity(manual_host,Some(45)).unwrap().logical_cpu_cores==Some(8)
            && capacity::Measured::default().capacity(manual_host,Some(45)).is_none()));
    }
    #[test]fn narrow_multi_configuration_renders_without_runtime_or_network(){let mut panel=MultiUi::new(None);let ctx=egui::Context::default();design::configure(&ctx);for count in [2,5]{while panel.specs.len()<count{panel.specs.push(default_spec(panel.specs.len()));}let mut used=(0.0_f32,0.0_f32);let output=ctx.run(egui::RawInput{screen_rect:Some(egui::Rect::from_min_size(egui::pos2(0.,0.),egui::vec2(360.,800.))),..Default::default()},|ctx|{egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(egui::Margin::same(14))).show(ctx,|ui|{egui::ScrollArea::vertical().auto_shrink([false,false]).show(ui,|ui|{let available=ui.available_width();ui.set_min_width(available);panel.draw(ui,ctx,true);used=(available,ui.min_rect().width());});});});assert!(!output.shapes.is_empty());assert!(used.0.is_finite()&&used.1<=used.0+4.0,"{} overflows: {:?}",count,used);}}
}

#[cfg(test)]
mod telegram_ui_tests {
    use super::*;
    use lap_core::{Control, ControlError, Frame};
    use lap_session_registry::{InstanceBackend, InstanceConfig, LiveBinding, ResourceBudget, ValidatedInstance};
    use std::{num::NonZeroU64, sync::atomic::AtomicUsize, time::{Duration, Instant, SystemTime, UNIX_EPOCH}};
    struct Fake { binding:LiveBinding, ready:AtomicBool, touches:AtomicUsize, marker:u32, captures:Option<Arc<AtomicUsize>> }
    impl Control for Fake {
        fn status(&self)->Result<String,ControlError>{Ok("ready".into())}
        fn screenshot(&self)->Result<Frame,ControlError>{
            if let Some(captures)=&self.captures {
                captures.fetch_add(1,Ordering::SeqCst);
                let mut png=std::io::Cursor::new(Vec::new());
                image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(160,240,image::Rgba([self.marker as u8,0,0,255])))
                    .write_to(&mut png,image::ImageFormat::Png).unwrap();
                Ok(Frame{png:png.into_inner(),width:160,height:240})
            }else{Ok(Frame{png:b"\x89PNG\r\n\x1a\n".to_vec(),width:self.marker,height:1})}
        }
        fn tap(&self,_:u32,_:u32)->Result<(),ControlError>{self.touches.fetch_add(1,Ordering::SeqCst);Ok(())}
        fn swipe(&self,_:u32,_:u32,_:u32,_:u32,_:u32)->Result<(),ControlError>{self.tap(0,0)}
        fn key(&self,_:ControlKey)->Result<(),ControlError>{self.tap(0,0)}
        fn start(&self)->Result<(),ControlError>{self.ready.store(true,Ordering::SeqCst);Ok(())}
        fn stop(&self)->Result<(),ControlError>{self.ready.store(false,Ordering::SeqCst);Ok(())}
    }
    impl InstanceBackend for Fake {
        fn is_owned_process_running(&self)->Result<bool,ControlError>{Ok(self.ready.load(Ordering::SeqCst))}
        fn live_binding(&self)->Result<LiveBinding,ControlError>{Ok(self.binding.clone())}
    }
    type Poll=(Option<i64>,mpsc::Sender<Option<String>>);
    type Reply=(i64,String,Option<u32>);
    fn recv<T>(rx:&mpsc::Receiver<T>)->T{rx.recv_timeout(Duration::from_secs(8)).expect("fixture timed out")}
    fn update(id:u64,user:i64,chat_type:&str,text:&str,date:i64)->String{
        format!(r#"{{"update_id":{id},"message":{{"date":{date},"chat":{{"id":{user},"type":"{chat_type}"}},"from":{{"id":{user},"is_bot":false}},"text":"{text}"}}}}"#)
    }
    fn batch(rows:Vec<String>)->String{format!("[{}]",rows.join(","))}
    #[test]
    fn group_transport_remains_separately_gated(){assert_eq!(group::production_runner().is_some(),cfg!(feature="multi-telegram-preview"));}
    #[test]
    fn private_scan_clicks_bind_to_exact_profile_and_discard_a_late_result() {
        let owner=local_owner();let root=tempfile::tempdir().unwrap();
        let devices=[InstanceId::parse("device-1").unwrap(),InstanceId::parse("device-2").unwrap()];
        let limits=RegistryLimits{max_slots:2,budget:ResourceBudget{ram_mib:6144,cpu_millicores:4000}};
        let configs=devices.iter().map(|id|{
            let avd_root=root.path().join(id.as_str());std::fs::create_dir(&avd_root).unwrap();
            InstanceConfig{owner,id:id.as_str().into(),avd_name:id.as_str().into(),avd_root,expected_grpc_port:None,resources:ResourceBudget{ram_mib:3072,cpu_millicores:2000}}
        }).collect();
        let counters=[Arc::new(AtomicUsize::new(0)),Arc::new(AtomicUsize::new(0))];
        let backends=Mutex::new(Vec::new());
        let registry=Arc::new(SessionRegistry::new(limits,configs,&|spec:&ValidatedInstance|->Result<Arc<dyn InstanceBackend>,ControlError>{
            let marker=if spec.id()==&devices[0]{1}else{2};
            let n=NonZeroU64::new(marker).unwrap();
            let b=Arc::new(Fake{binding:LiveBinding{instance_id:spec.id().clone(),avd_name:spec.avd_name().into(),canonical_avd_root:spec.avd_root().into(),owned_process_instance:n,local_grpc_port:8500+marker as u16,opaque_auth_scope:n,process_owned:true,loopback_only:true,authenticated:true},marker:marker as u32,ready:AtomicBool::new(false),touches:AtomicUsize::new(0),captures:Some(counters[(marker-1) as usize].clone())});
            backends.lock().unwrap().push(b.clone());Ok(b)
        }).unwrap());
        for id in &devices{registry.start(owner,Some(id.as_str())).unwrap();}
        registry.select(owner,devices[0].as_str()).unwrap();
        let (seen_tx,seen_rx)=mpsc::channel();let (release_tx,release_rx)=mpsc::channel();
        let release_rx=Mutex::new(release_rx);let (late_tx,late)=mpsc::channel();
        let inspect:inspect::Reader=Arc::new(move|px,lang,allowed|{
            let marker=px.rgba[0];assert_eq!((px.width,px.height),(160,240));
            seen_tx.send((marker,lang)).unwrap();
            if marker==1{
                // Deliberately return an obsolete "found" after changing AVD.
                release_rx.lock().unwrap().recv_timeout(Duration::from_secs(8)).unwrap();
                late_tx.send(allowed()).unwrap();
            }
            Ok(Some(inspect::Hint{scene:if marker==1{"A-private"}else{"B-private"},detail:"Fixture only."}))
        });
        let mut p=MultiUi::with_reader(None,None,inspect);
        p.tx.send(Work::FixtureRegistry(registry.clone(),limits)).unwrap();
        let ctx=egui::Context::default();design::configure(&ctx);ctx.style_mut(|v|v.animation_time=0.);
        let wait=|p:&mut MultiUi, pred:&dyn Fn(&MultiUi)->bool| {
            let deadline=Instant::now()+Duration::from_secs(8);
            loop{p.drain(&ctx);if pred(p){break;}assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(5));}
        };
        let draw=|p:&mut MultiUi,events|ctx.run(egui::RawInput{
            screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(395.,2000.))),events,..Default::default()
        },|ctx|{egui::CentralPanel::default().show(ctx,|ui|p.draw(ui,ctx,true));});
        let click=|p:&mut MultiUi,label:&str|{
            let at=draw(p,vec![]).shapes.iter().find_map(|s|match &s.shape{
                egui::Shape::Text(t) if t.galley.text()==label=>Some(t.visual_bounding_rect().center()),_=>None,
            }).unwrap_or_else(||panic!("missing {label}"));
            for pressed in [true,false]{draw(p,vec![egui::Event::PointerMoved(at),
                egui::Event::PointerButton{pos:at,button:egui::PointerButton::Primary,pressed,modifiers:Default::default()}]);}
        };
        wait(&mut p,&|p|p.owns_registry());click(&mut p,"Локальный экран");
        wait(&mut p,&|p|p.selector.preview_ticket().is_some());assert_eq!(counters[0].load(Ordering::Acquire),0);
        let old=p.selector.preview_ticket().unwrap().clone();
        click(&mut p,"Распознать экран");
        assert_eq!(recv(&seen_rx),(1,Language::Russian));assert!(p.manual_busy);
        p.close_preview();assert!(p.hint.is_none());
        click(&mut p,"Выбрать сеанс");wait(&mut p,&|p|!p.busy);
        click(&mut p,"Локальный экран");wait(&mut p,&|p|p.selector.preview_ticket().is_some());
        assert_eq!(p.selector.preview_ticket().unwrap().target,devices[1]);
        click(&mut p,"EN");
        // The worker is still responsive, but a second OCR job/capture cannot start.
        click(&mut p,"Распознать экран");wait(&mut p,&|p|!p.manual_busy);
        assert!(p.hint.as_ref().is_some_and(|(_,h)|h.is_err()));
        assert_eq!(counters[1].load(Ordering::Acquire),0);
        release_tx.send(()).unwrap();assert!(!recv(&late));
        let deadline=Instant::now()+Duration::from_secs(8);
        loop {
            assert!(Instant::now()<deadline);click(&mut p,"Распознать экран");wait(&mut p,&|p|!p.manual_busy);
            if p.hint.as_ref().is_some_and(|(_,h)|matches!(h,Ok(Some(_)))){break;}
        }
        assert_eq!(recv(&seen_rx),(2,Language::English));
        let all=draw(&mut p,vec![]).shapes;
        let has=|value:&str|all.iter().any(|s|matches!(&s.shape,egui::Shape::Text(t) if t.galley.text()==value));
        assert!(has("B-private")&&!has("A-private"));
        assert!(counters.iter().all(|n|n.load(Ordering::Acquire)==1));
        assert!(backends.lock().unwrap().iter().all(|b|b.touches.load(Ordering::Acquire)==0));
        p.close_preview();assert!(p.hint.is_none()&&!permit(&p.gate,&old));
        // A subsequent registry can reuse device-1; it cannot reuse a ticket.
        let mut selector=InstanceSelector::default();registry.select(owner,devices[0].as_str()).unwrap();
        let mut seq=0;selector.apply_snapshot(snapshot(&registry,limits,&mut seq));
        let a=selector.accept_preview(&devices[0],true).unwrap();
        selector.clear_registry();selector.apply_snapshot(snapshot(&registry,limits,&mut seq));
        let b=selector.accept_preview(&devices[0],true).unwrap();assert_ne!(a,b);assert!(!selector.accepts_frame(&a));
        p.stop_all();wait(&mut p,&|p|!p.stopping);
    }
    #[test]
    fn actual_multi_panel_grants_revokes_and_drains_private_preview_with_real_scoped_parser() {
        let owner=local_owner();let root=tempfile::tempdir().unwrap();
        let devices:Vec<_>=(1..=3).map(|i|InstanceId::parse(&format!("device-{i}")).unwrap()).collect();
        let limits=RegistryLimits{max_slots:3,budget:ResourceBudget{ram_mib:9000,cpu_millicores:6000}};
        let configs=devices.iter().map(|id|{
            let avd_root=root.path().join(id.as_str());std::fs::create_dir(&avd_root).unwrap();
            InstanceConfig{owner,id:id.as_str().into(),avd_name:id.as_str().into(),avd_root,expected_grpc_port:None,resources:ResourceBudget{ram_mib:3000,cpu_millicores:2000}}
        }).collect();
        let backends=Mutex::new(Vec::new());
        let factory=|spec:&ValidatedInstance|->Result<Arc<dyn InstanceBackend>,ControlError>{
            let marker=spec.id().as_str().chars().last().unwrap().to_digit(10).unwrap();
            let number=NonZeroU64::new(u64::from(marker)).unwrap();
            let backend=Arc::new(Fake{binding:LiveBinding{instance_id:spec.id().clone(),avd_name:spec.avd_name().into(),canonical_avd_root:spec.avd_root().into(),owned_process_instance:number,local_grpc_port:8500+marker as u16,opaque_auth_scope:number,process_owned:true,loopback_only:true,authenticated:true},marker,ready:AtomicBool::new(false),touches:AtomicUsize::new(0),captures:None});
            backends.lock().unwrap().push(backend.clone());Ok(backend)
        };
        let registry=Arc::new(SessionRegistry::new(limits,configs,&factory).unwrap());
        let backends=backends.into_inner().unwrap();
        for id in &devices{registry.start(owner,Some(id.as_str())).unwrap();}
        registry.select(owner,devices[1].as_str()).unwrap();
        let (poll_tx,polls)=mpsc::channel::<Poll>();let (reply_tx,replies)=mpsc::channel::<Reply>();
        let (finish_tx,finish_rx)=mpsc::channel::<()>();let finish_rx=Arc::new(Mutex::new(finish_rx));
        let block=Arc::new(AtomicBool::new(false));let block_reply=block.clone();
        let runner:group::Runner=Arc::new(move|config,devices,stop|{
            let stop_poll=stop.clone();let block_reply=block_reply.clone();let finish_rx=finish_rx.clone();
            lap_core::run_scoped_fixture(config,devices,stop,|offset,_|{
                let (send,wait)=mpsc::channel();if poll_tx.send((offset,send)).is_err(){return None;}
                loop{match wait.recv_timeout(Duration::from_millis(10)){Ok(response)=>return response,Err(mpsc::RecvTimeoutError::Disconnected)=>return None,Err(mpsc::RecvTimeoutError::Timeout) if stop_poll.load(Ordering::Acquire)=>return None,Err(_)=>{}}}
            },|chat,text,frame|{
                let marker=frame.map(|f|f.width);let _=reply_tx.send((chat,text.into(),marker));
                // Bound fixture waits even on failed assertions; no hanging native test.
                if marker.is_some()&&block_reply.swap(false,Ordering::AcqRel){let _=finish_rx.lock().unwrap().recv_timeout(Duration::from_secs(8));}
            })
        });
        let mut panel=MultiUi::with_runner(None,Some(runner));
        panel.tx.send(Work::FixtureRegistry(registry.clone(),limits)).unwrap();
        let ctx=egui::Context::default();design::configure(&ctx);ctx.style_mut(|s|s.animation_time=0.);
        let wait=|p:&mut MultiUi, predicate:&dyn Fn(&MultiUi)->bool|{
            let deadline=Instant::now()+Duration::from_secs(8);
            loop {p.drain(&ctx);if predicate(p){break;}assert!(Instant::now()<deadline,"UI worker timed out");thread::sleep(Duration::from_millis(5));}
        };
        wait(&mut panel,&|p|p.owns_registry());
        let frame=|p:&mut MultiUi,events|ctx.run(egui::RawInput{screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(414.,2200.))),events,..Default::default()},|ctx|{egui::CentralPanel::default().show(ctx,|u|p.draw(u,ctx,true));});
        let click=|p:&mut MultiUi,label:&str,n:usize|{
            let at=frame(p,vec![]).shapes.iter().filter_map(|s|match &s.shape{egui::Shape::Text(t) if t.galley.text()==label=>Some(t.visual_bounding_rect().center()),_=>None}).nth(n).unwrap_or_else(||panic!("missing control {label}"));
            for pressed in [true,false]{frame(p,vec![egui::Event::PointerMoved(at),egui::Event::PointerButton{pos:at,button:egui::PointerButton::Primary,pressed,modifiers:Default::default()}]);}
        };
        panel.telegram.test_enter("123:fixture",&[(devices[0].clone(),17),(devices[1].clone(),18),(devices[2].clone(),17)]);
        click(&mut panel,"Запустить групповой Telegram",0);assert!(!panel.telegram_pending_or_running());assert!(polls.try_recv().is_err());
        for i in [0,1]{click(&mut panel,"Разрешаю ручное управление и снимки этого AVD",i);}
        click(&mut panel,"Запустить групповой Telegram",0);
        wait(&mut panel,&|p|!p.telegram_busy&&p.telegram.running());
        assert_eq!(panel.telegram.test_grants(),[(devices[0].clone(),17),(devices[1].clone(),18)]);
        let now=SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64+2;
        let upd=|seq,user,text|update(seq,user,"private",text,now);
        let (offset,send)=recv(&polls);assert_eq!(offset,Some(-1));send.send(Some(batch(vec![upd(1,17,"/tap 1 1")]))).unwrap();
        let (offset,send)=recv(&polls);assert_eq!(offset,Some(2));
        send.send(Some(batch(vec![upd(2,17,"/devices"),upd(3,17,"/select device-2"),upd(4,17,"/select device-3"),upd(5,17,"/select device-1"),upd(6,18,"/select device-2"),upd(7,19,"/tap 1 1"),update(8,17,"group","/tap 1 1",now),upd(9,17,"/tap 1 1"),upd(10,18,"/screen")]))).unwrap();
        let first=recv(&replies);assert_eq!(first.0,17);assert!(first.1.contains("device-1")&&!first.1.contains("device-2")&&!first.1.contains("device-3"));
        for _ in 0..5{let (user,text,marker)=recv(&replies);assert!([17,18].contains(&user));assert!(marker.is_none());assert!(!text.contains("fixture"));}
        assert_eq!(recv(&replies),(18,"device-2".into(),Some(2)));
        assert_eq!(backends[0].touches.load(Ordering::SeqCst),1);assert_eq!(backends[1].touches.load(Ordering::SeqCst),0);assert_eq!(backends[2].touches.load(Ordering::SeqCst),0);
        let (_,send)=recv(&polls);block.store(true,Ordering::Release);send.send(Some(batch(vec![upd(11,17,"/screen")]))).unwrap();
        assert_eq!(recv(&replies),(17,"device-1".into(),Some(1)));
        click(&mut panel,"Отозвать доступ",0);thread::sleep(Duration::from_millis(30));panel.drain(&ctx);assert!(panel.telegram_busy); // already-started upload must be drained before local confirmation
        finish_tx.send(()).unwrap();wait(&mut panel,&|p|!p.telegram_busy);assert_eq!(panel.telegram.test_grants(),[(devices[1].clone(),18)]);
        let (_,send)=recv(&polls);send.send(Some(batch(vec![upd(12,17,"/tap 9 9"),upd(13,18,"/status")]))).unwrap();
        assert_eq!(recv(&replies).0,17);let (user,status,_)=recv(&replies);assert_eq!(user,18);assert!(status.contains("device-2"));assert_eq!(backends[0].touches.load(Ordering::SeqCst),1);
        // Clicking local private screen for the selected B drains B without
        // consulting Telegram selections. A cannot be restored by closing UI.
        let (_,send)=recv(&polls);block.store(true,Ordering::Release);send.send(Some(batch(vec![upd(14,18,"/screen")]))).unwrap();assert_eq!(recv(&replies).2,Some(2));
        click(&mut panel,"Локальный экран",0);thread::sleep(Duration::from_millis(30));panel.drain(&ctx);assert!(panel.selector.preview_ticket().is_none());
        finish_tx.send(()).unwrap();wait(&mut panel,&|p|p.selector.preview_ticket().is_some());assert!(panel.telegram.test_grants().is_empty());
        let (_,send)=recv(&polls);send.send(Some(batch(vec![upd(15,18,"/screen")]))).unwrap();assert_eq!(recv(&replies).2,None);
        panel.close_preview();click(&mut panel,"Остановить групповой Telegram",0);wait(&mut panel,&|p|!p.telegram_pending_or_running());assert!(panel.telegram.test_grants().is_empty());
        // No restart from old local grants; explicit consent must be supplied anew.
        click(&mut panel,"Запустить групповой Telegram",0);assert!(!panel.telegram_pending_or_running());
        click(&mut panel,"Разрешаю ручное управление и снимки этого AVD",1);click(&mut panel,"Запустить групповой Telegram",0);wait(&mut panel,&|p|p.telegram.running());
        // Drain any queued empty poll from previous stopped worker.
        let deadline=Instant::now()+Duration::from_secs(8);loop{let (offset,send)=recv(&polls);if offset==Some(-1)&&send.send(None).is_ok(){break;}assert!(Instant::now()<deadline);}
        wait(&mut panel,&|p|!p.telegram_pending_or_running());assert!(panel.telegram.test_message().contains("409"));assert!(panel.telegram.test_grants().is_empty());
        panel.stop_all();wait(&mut panel,&|p|!p.stopping);assert!(backends.iter().all(|b|!b.ready.load(Ordering::Acquire)));
    }
}
