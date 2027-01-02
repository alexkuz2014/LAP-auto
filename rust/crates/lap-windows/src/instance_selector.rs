//! Owner-scoped registry selector and exact private preview tickets.
//! This component renders only owner-scoped snapshots produced by a trusted
//! registry worker. It intentionally does not launch or attach emulators.
//! Wire only after a real verified InstanceBackend factory is integrated.
use crate::design::{self,Icon};
use eframe::egui;
use lap_session_registry::{InstanceId,InstanceStatus,InstanceSummary,Readiness,ResourceBudget};

#[derive(Clone,Debug)]
pub struct InstanceCard {
    pub summary:InstanceSummary,
    /// None means no authenticated recent result, not a stopped instance.
    pub status:Option<InstanceStatus>,
}
#[derive(Clone,Debug)]
pub struct OwnerSnapshot {
    pub request_id:u64,
    pub instances:Vec<InstanceCard>,
    pub selected:Option<InstanceId>,
    pub reserved:Option<ResourceBudget>,
    pub limit:ResourceBudget,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum InstanceOperation { Select,RefreshStatus,Start,Stop,OpenPrivatePreview }
/// Always passes an explicit checked target ID. Never reroute a tap/stop to
/// `target=None` or choose a fallback instance if selection changes.
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct InstanceIntent {pub target:InstanceId,pub operation:InstanceOperation}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct ViewportTicket {pub target:InstanceId,pub epoch:u64}
#[derive(Default)]
pub struct InstanceSelector {
    snapshot:Option<OwnerSnapshot>,
    pending:Option<InstanceIntent>,
    preview:Option<ViewportTicket>,
    epoch:u64,
    latest_requested:u64,
}
impl InstanceSelector {
    /// Every worker snapshot has the request ID assigned when dispatched;
    /// older responses never update the visible selected target or status.
    pub fn expect_snapshot(&mut self,request_id:u64){self.latest_requested=self.latest_requested.max(request_id);}
    pub fn apply_snapshot(&mut self,snapshot:OwnerSnapshot)->bool {
        if snapshot.request_id<self.latest_requested||self.snapshot.as_ref().is_some_and(|s|snapshot.request_id<s.request_id){return false;}
        let count=snapshot.instances.len();
        if !(2..=5).contains(&count)||snapshot.selected.as_ref().is_some_and(|id|!snapshot.instances.iter().any(|r|&r.summary.id==id)){return false;}
        let selection_changed=self.snapshot.as_ref().and_then(|s|s.selected.as_ref())!=snapshot.selected.as_ref();
        let preview_no_longer_ready=self.preview.as_ref().is_some_and(|ticket|!snapshot.instances.iter().any(|r|r.summary.id==ticket.target&&r.status==Some(InstanceStatus::Running(Readiness::Ready))));
        if selection_changed||preview_no_longer_ready{self.close_preview();}
        self.snapshot=Some(snapshot);self.pending=None;true
    }
    /// Reusing "device-1" in another registry must not recreate its old
    /// ticket: a bounded OCR worker can outlive a view or registry.
    pub fn clear_registry(&mut self) {
        self.close_preview();self.snapshot=None;self.pending=None;self.latest_requested=0;
    }
    pub fn close_preview(&mut self){self.epoch=self.epoch.wrapping_add(1);self.preview=None;}
    /// Called only after worker confirms exact-instance private preview, after
    /// remote polling has fully stopped. No frame is accepted until then.
    pub fn accept_preview(&mut self,target:&InstanceId,remote_stopped:bool)->Option<ViewportTicket>{
        self.close_preview();if !remote_stopped{return None;}
        let snapshot=self.snapshot.as_ref()?;
        if snapshot.selected.as_ref()!=Some(target)||!snapshot.instances.iter().any(|r|r.summary.id==*target&&r.status==Some(InstanceStatus::Running(Readiness::Ready))){return None;}
        let ticket=ViewportTicket{target:target.clone(),epoch:self.epoch};self.preview=Some(ticket.clone());Some(ticket)
    }
    pub fn accepts_frame(&self,ticket:&ViewportTicket)->bool{self.preview.as_ref()==Some(ticket)}
    pub fn preview_ticket(&self)->Option<&ViewportTicket>{self.preview.as_ref()}
    pub fn telegram_rows(&self)->Vec<(InstanceId,bool)>{self.snapshot.as_ref().map(|s|s.instances.iter().map(|r|(r.summary.id.clone(),r.status==Some(InstanceStatus::Running(Readiness::Ready)))).collect()).unwrap_or_default()}
    pub fn begin_intent(&mut self,intent:InstanceIntent){
        // Clear potentially sensitive prior frames at dispatch, NOT at response.
        if intent.operation!=InstanceOperation::RefreshStatus{self.close_preview();}
        self.pending=Some(intent);
    }
    pub fn draw(&mut self,ui:&mut egui::Ui,remote_stopped:bool)->Option<InstanceIntent>{
        design::section(ui,"Android-сеансы","До пяти отдельных AVD. Каждый сеанс имеет свой профиль и отдельные данные.");
        let Some(snapshot)=self.snapshot.as_ref()else{
            design::card(ui,|ui|design::placeholder(ui,Icon::Device,"Нет проверенных сеансов","Сначала настройте отдельные AVD. Общая папка данных или чужой процесс не допускаются."));return None;
        };
        let mut next=None;
        design::card(ui,|ui|{
            design::title(ui,Icon::Device,"Ресурсы хоста");
            if let Some(reserved)=snapshot.reserved{
                ui.label(egui::RichText::new(format!("{} / {} MiB RAM",reserved.ram_mib,snapshot.limit.ram_mib)).strong().color(design::TEXT));
                let fraction=(reserved.ram_mib as f32/snapshot.limit.ram_mib.max(1) as f32).clamp(0.0,1.0);
                ui.add(egui::ProgressBar::new(fraction).fill(design::ACCENT).desired_width(ui.available_width()));
                design::muted(ui,format!("{} / {} mCPU зарезервировано",reserved.cpu_millicores,snapshot.limit.cpu_millicores));
            }else{design::muted(ui,"Текущий учёт ресурсов не подтверждён.");}
        });
        for row in &snapshot.instances {
            let id=&row.summary.id;
            let selected=snapshot.selected.as_ref()==Some(id);
            let (label,color)=match row.status{
                Some(InstanceStatus::Stopped)=>("Остановлен",design::MUTED),
                Some(InstanceStatus::Running(Readiness::Ready))=>("Готов",design::ACCENT),
                Some(InstanceStatus::Running(Readiness::Booting))=>("Запуск…",design::MUTED),
                Some(InstanceStatus::Running(Readiness::Unknown))=>("Требует проверки",design::ERROR),
                Some(InstanceStatus::Quarantined)=>("Изолирован",design::ERROR),
                None=>("Не проверен",design::MUTED),
            };
            design::card(ui,|ui|{
                ui.horizontal(|ui|{design::badge(ui,label,color);if selected{design::badge(ui,"Выбран",design::ACCENT);}});
                design::title(ui,Icon::Device,id.as_str());
                design::muted(ui,format!("{} · {} MiB · {:.1} CPU",row.summary.avd_name,row.summary.resources.ram_mib,row.summary.resources.cpu_millicores as f32/1000.0));
                let available=self.pending.is_none();
                let new=|operation|Some(InstanceIntent{target:id.clone(),operation});
                if !selected&&design::action(ui,"Выбрать сеанс",Icon::Check,true,available).clicked(){next=new(InstanceOperation::Select);}
                if design::action(ui,"Проверить состояние",Icon::Refresh,false,available).clicked(){next=new(InstanceOperation::RefreshStatus);}
                match row.status {
                    Some(InstanceStatus::Stopped)=>if design::action(ui,"Запустить этот AVD",Icon::Play,true,available).clicked(){next=new(InstanceOperation::Start);},
                    Some(InstanceStatus::Running(_))=>{
                        if design::action(ui,"Остановить этот AVD",Icon::Stop,false,available).clicked(){next=new(InstanceOperation::Stop);}
                        if selected&&row.status==Some(InstanceStatus::Running(Readiness::Ready))&&design::action(ui,"Локальный экран",Icon::Eye,true,available&&remote_stopped).clicked(){next=new(InstanceOperation::OpenPrivatePreview);}
                    }
                    Some(InstanceStatus::Quarantined)=>design::muted(ui,"Конфликт принадлежности или привязки. Ресурсы удерживаются; автоматического присоединения и остановки чужого процесса нет."),
                    None=>{},
                }
            });
        }
        next
    }
}
