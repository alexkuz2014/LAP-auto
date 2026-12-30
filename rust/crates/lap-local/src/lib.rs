//! Typed local application facade. No Telegram token, transport, emulated device,
//! or background work. The caller must instantiate its own local-only session.
use lap_core::{BotExtension, ControlError};
use lap_planner::LocalPlanner;
use lap_link::LocalProfileLink;
use std::collections::BTreeSet;
use lap_reminders::LocalReminders;
use lap_tracker::TrackerExtension;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_OWNER_ID: i64 = 4_503_599_627_370_495;
const MAX_TIME: i64 = 253_402_300_799;
const MAX_ID: u64 = 1_000_000_000_000;
const MAX_RESOURCE_AMOUNT: u64 = 1_000_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Construction, Research, Resources, Troops, Heroes, Equipment, Alliance,
    Events, Caravans, Rewards, Shield, Reports,
}
impl Category {
    pub const ALL: [Self; 12] = [Self::Construction, Self::Research, Self::Resources, Self::Troops, Self::Heroes, Self::Equipment, Self::Alliance, Self::Events, Self::Caravans, Self::Rewards, Self::Shield, Self::Reports];
    pub fn as_str(self) -> &'static str { match self {
        Self::Construction=>"construction", Self::Research=>"research", Self::Resources=>"resources", Self::Troops=>"troops",
        Self::Heroes=>"heroes", Self::Equipment=>"equipment", Self::Alliance=>"alliance", Self::Events=>"events",
        Self::Caravans=>"caravans", Self::Rewards=>"rewards", Self::Shield=>"shield", Self::Reports=>"reports",
    } }
}
impl std::fmt::Display for Category {
    fn fmt(&self, f:&mut std::fmt::Formatter<'_>)->std::fmt::Result { f.write_str(self.as_str()) }
}

/// These actions deliberately have no automatic device or account controls.
/// Free text labels are private user content: do not store credentials in them.
#[derive(Clone)]
pub enum PlannerAction {
    Help,
    Profiles,
    CurrentProfile,
    SelectProfile { alias: String },
    Tasks,
    Today,
    Category { category: Category },
    AddTask { category: Category, minutes: u64, label: String },
    TaskDone { id: u64 },
    TaskCancel { id: u64 },
    ArchiveTasks,
    Resources,
    ResourceSet { name: String, amount: u64 },
    ResourceAdjust { name: String, delta: i64 },
    Report,
    Audit,
    CalcTime { minutes: u64, bonus_percent: u64 },
    CalcResources { target: u64, stock: u64, rate: u64 },
    CalcTrain { count: u64, seconds: u64, queues: u64 },
}

/// Status is always local; Player and Alliance make at most one explicit
/// read-only request only when the owner supplied a tracker API key locally.
#[derive(Clone)]
pub enum TrackerAction { Status, Player { uid: u64 }, Alliance { server: u32, tag: String } }

/// In-memory reminder records, default disabled. Due/ack are manual and no
/// background messages are sent. Reminder IDs and planner task IDs are separate.
#[derive(Clone)]
pub enum ReminderAction {
    Enable, Disable, List, Due,
    Add { category: Category, minutes: u64, label: String },
    Acknowledge { id: u64 }, Cancel { id: u64 }, Archive,
}

#[derive(Clone)]
pub enum LocalAction { Planner(PlannerAction), Tracker(TrackerAction), Reminders(ReminderAction) }

fn invalid(message: &'static str) -> ControlError { ControlError::new(message) }
fn valid_owner(owner: i64) -> bool { (1..=MAX_OWNER_ID).contains(&owner) }
fn checked_alias(value: &str) -> Result<&str,ControlError> {
    if value.is_empty() || value.len()>24 || !value.bytes().all(|b|b.is_ascii_alphanumeric() || b==b'_' || b==b'-') {
        return Err(invalid("Имя: 1–24 латинские буквы, цифры, дефис или подчёркивание."));
    }
    Ok(value)
}
fn checked_label(value:&str)->Result<String,ControlError> {
    if value.len()>180 || value.trim().is_empty() || value.chars().any(|c|c.is_control()) {
        return Err(invalid("Описание: 1–180 байт без управляющих символов."));
    }
    let label=value.split_whitespace().collect::<Vec<_>>().join(" ");
    if label.is_empty() { return Err(invalid("Описание не должно быть пустым.")); }
    Ok(label)
}
fn checked_minutes(value:u64)->Result<u64,ControlError> {
    if !(1..=43_200).contains(&value) { return Err(invalid("Срок: 1–43200 минут.")); } Ok(value)
}
fn checked_id(value:u64)->Result<u64,ControlError> {
    if !(1..=MAX_ID).contains(&value) { return Err(invalid("Введите положительный ID записи.")); } Ok(value)
}
fn checked_tag(value:&str)->Result<&str,ControlError> {
    let label=value.strip_prefix('[').and_then(|s|s.strip_suffix(']')).unwrap_or(value);
    if label.is_empty() || label.chars().count()>32 || label.len()>128 || !label.chars().all(|c|c.is_alphanumeric() || c=='_' || c=='-') {
        return Err(invalid("Тег альянса: 1–32 буквы, цифры, дефис или подчёркивание."));
    }
    Ok(label)
}

impl PlannerAction {
    fn command(self)->Result<String,ControlError> {
        Ok(match self {
            Self::Help=>"/plan".into(), Self::Profiles=>"/profiles".into(), Self::CurrentProfile=>"/profile".into(),
            Self::SelectProfile{alias}=>format!("/profile {}",checked_alias(&alias)?),
            Self::Tasks=>"/tasks".into(), Self::Today=>"/today".into(),
            Self::Category{category}=>format!("/category {}",category.as_str()),
            Self::AddTask{category,minutes,label}=>format!("/task_add {} {} {}",category.as_str(),checked_minutes(minutes)?,checked_label(&label)?),
            Self::TaskDone{id}=>format!("/task_done {}",checked_id(id)?),
            Self::TaskCancel{id}=>format!("/task_cancel {}",checked_id(id)?),
            Self::ArchiveTasks=>"/task_archive".into(),Self::Resources=>"/resources".into(),
            Self::ResourceSet{name,amount}=>{
                if amount>MAX_RESOURCE_AMOUNT {return Err(invalid("Недопустимое количество ресурсов."));}
                format!("/resource_set {} {amount}",checked_alias(&name)?)
            },
            Self::ResourceAdjust{name,delta}=>{
                if delta==0 || delta.unsigned_abs()>MAX_RESOURCE_AMOUNT {return Err(invalid("Недопустимое изменение ресурсов."));}
                format!("/resource_adjust {} {delta:+}",checked_alias(&name)?)
            },
            Self::Report=>"/report".into(),Self::Audit=>"/audit".into(),
            Self::CalcTime{minutes,bonus_percent}=>{
                if !(1..=10_000_000).contains(&minutes)||bonus_percent>10_000{return Err(invalid("Проверьте время и бонус скорости."));}
                format!("/calc_time {minutes} {bonus_percent}")
            },
            Self::CalcResources{target,stock,rate}=>{
                if target>MAX_RESOURCE_AMOUNT||stock>MAX_RESOURCE_AMOUNT||!(1..=MAX_RESOURCE_AMOUNT).contains(&rate){return Err(invalid("Проверьте цель, запас и скорость накопления."));}
                format!("/calc_resources {target} {stock} {rate}")
            },
            Self::CalcTrain{count,seconds,queues}=>{
                if !(1..=1_000_000).contains(&count)||!(1..=1_000_000).contains(&seconds)||!(1..=100).contains(&queues){return Err(invalid("Проверьте количество, длительность и очереди."));}
                format!("/calc_train {count} {seconds} {queues}")
            },
        })
    }
}
impl TrackerAction {
    fn command(self)->Result<String,ControlError> {
        Ok(match self {
            Self::Status=>"/tracker".into(),
            Self::Player{uid}=>{if uid==0{return Err(invalid("UID должен быть положительным числом."));}format!("/tracker_player {uid}")},
            Self::Alliance{server,tag}=>{if server==0{return Err(invalid("Номер сервера должен быть положительным числом."));}format!("/tracker_alliance {server} {}",checked_tag(&tag)?)},
        })
    }
}
impl ReminderAction {
    fn command(self)->Result<String,ControlError> {
        Ok(match self {
            Self::Enable=>"/reminders_on".into(),Self::Disable=>"/reminders_off".into(),Self::List=>"/reminders".into(),Self::Due=>"/reminders_due".into(),
            Self::Add{category,minutes,label}=>format!("/reminder_add {} {} {}",category.as_str(),checked_minutes(minutes)?,checked_label(&label)?),
            Self::Acknowledge{id}=>format!("/reminder_ack {}",checked_id(id)?),Self::Cancel{id}=>format!("/reminder_cancel {}",checked_id(id)?),Self::Archive=>"/reminder_archive".into(),
        })
    }
}

/// One independent local application session. The caller chooses a positive
/// **local-only identifier** (e.g. 1), which is NOT a Telegram ID or account.
/// Do not share the planner/reminder instances or identifier namespace with a
/// Telegram dispatcher. Keep the same `Arc<LocalSaas>` during the GUI session.
/// All objects are memory-only; tracker starts disabled. Construction performs
/// no network or disk operation.
pub struct LocalSaas {
    owner_id: i64,
    planner: Arc<LocalPlanner>,
    reminders: LocalReminders,
    tracker: Mutex<Arc<TrackerExtension>>,
    bot_link: Mutex<Option<Arc<LocalProfileLink>>>,
}
impl LocalSaas {
    pub fn new(owner_id:i64)->Result<Self,ControlError> {
        if !valid_owner(owner_id) { return Err(invalid("Недопустимый локальный ID владельца.")); }
        Ok(Self {owner_id,planner:Arc::new(LocalPlanner::default()),reminders:LocalReminders::default(),tracker:Mutex::new(Arc::new(TrackerExtension::disabled())),bot_link:Mutex::new(None)})
    }
    /// Explicit local UI only. Neither endpoint is a Telegram/link command.
    pub fn export_plan(&self) -> Result<(String, Vec<u8>), ControlError> {
        self.planner.export_selected_plan(self.owner_id)
    }
    pub fn import_plan(&self, alias: &str, plan: &lap_planner::PortablePlan) -> Result<(), ControlError> {
        self.planner.import_as_new_profile(self.owner_id, alias, plan)
    }
    pub fn owner_id(&self)->i64 { self.owner_id }
    pub fn is_persistent(&self)->bool { self.planner.is_persistent() }
    pub fn tracker_enabled(&self)->bool { self.tracker.lock().map(|value|value.is_enabled()).unwrap_or(false) }

    /// Exact local aliases for a structured local consent form; not a remote API.
    pub fn local_profile_aliases(&self)->Result<Vec<String>,ControlError>{self.planner.profile_aliases(self.owner_id)}

    /// Create a new, unlinked router for a new bot session. Call only when the
    /// old bot session is stopping/stopped. Permanently revokes any old router.
    /// User must separately confirm a specific local alias and authorized ID on
    /// the returned object's link_profile method; never auto-link after discovery.
    pub fn new_bot_link(&self,authorized:BTreeSet<i64>)->Result<Arc<LocalProfileLink>,ControlError>{
        let next=Arc::new(LocalProfileLink::new(self.planner.clone(),self.owner_id,authorized)?);
        let mut current=self.bot_link.lock().map_err(|_|invalid("Связь профиля недоступна."))?;
        if let Some(previous)=current.as_ref(){previous.close_session()?;}
        *current=Some(next.clone());Ok(next)
    }
    pub fn close_bot_link(&self)->Result<(),ControlError>{
        let mut current=self.bot_link.lock().map_err(|_|invalid("Связь профиля недоступна."))?;
        if let Some(previous)=current.as_ref(){previous.close_session()?;}
        *current=None;Ok(())
    }

    /// Local-only key setup: no remote key verification, no API requests and no
    /// persistence. If validation fails, the previous state remains unchanged.
    /// A clone of the old transport may finish an in-flight explicit query; the
    /// GUI should avoid changing configuration during a pending worker request.
    pub fn set_tracker_key(&self, key:Option<&str>)->Result<(),ControlError> {
        let next=match key {
            Some(key)=>TrackerExtension::new(key).map_err(|error|ControlError::new(error.to_string()))?,
            None=>TrackerExtension::disabled(),
        };
        let mut tracker=self.tracker.lock().map_err(|_|invalid("Настройки трекера недоступны."))?;
        *tracker=Arc::new(next);
        Ok(())
    }

    /// Use a worker thread for explicitly requested tracker actions, since the
    /// provider query is synchronous. Returned text is an owner-facing result
    /// from the selected module, and may describe a domain validation failure;
    /// `Ok(text)` alone is not a guarantee of success of the requested action.
    pub fn execute(&self,action:LocalAction)->Result<String,ControlError> {
        let now=SystemTime::now().duration_since(UNIX_EPOCH).ok().and_then(|d|i64::try_from(d.as_secs()).ok()).ok_or_else(||invalid("Системное время недоступно."))?;
        self.execute_at(action,now)
    }
    /// Deterministic time for local planner/reminders only. A tracker request uses
    /// actual provider/monotonic rate-limit time; it does not use this fake clock.
    pub fn execute_at(&self,action:LocalAction,now_unix:i64)->Result<String,ControlError> {
        if !(0..=MAX_TIME).contains(&now_unix){return Err(invalid("Недопустимое системное время."));}
        let response=match action {
            LocalAction::Planner(action)=>self.planner.handle_at(self.owner_id,&action.command()?,now_unix),
            LocalAction::Reminders(action)=>self.reminders.handle_at(self.owner_id,&action.command()?,now_unix),
            LocalAction::Tracker(action)=>{
                let command=action.command()?;
                let tracker=self.tracker.lock().map_err(|_|invalid("Настройки трекера недоступны."))?.clone();
                // No lock held across the request and no Telegram transport involved.
                tracker.handle(self.owner_id,&command)
            },
        };
        response.ok_or_else(||invalid("Локальная операция недоступна."))
    }
}

impl Drop for LocalSaas {
    fn drop(&mut self){
        // If a remote dispatcher still holds an Arc to an old router, dropping
        // the local session must revoke it rather than keep access alive.
        let current=self.bot_link.get_mut().unwrap_or_else(|poisoned|poisoned.into_inner());
        if let Some(router)=current.take(){let _=router.close_session();}
    }
}

#[cfg(test)]
mod tests;
