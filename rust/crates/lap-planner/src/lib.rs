//! Offline, owner-scoped planning. No game API, credentials, or device actions.
pub mod event_window;
mod storage;
pub use storage::transfer::{PortablePlan, MAX_TRANSFER_BYTES};

use lap_core::{BotExtension, ControlError};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_PROFILES: usize = 12;
const MAX_TASKS: usize = 100;
const MAX_AUDIT: usize = 50;
const MAX_OWNERS: usize = 64;
const MAX_RESOURCES: usize = 32;
const MAX_RESOURCE_AMOUNT: u64 = 1_000_000_000_000;
const MAX_OWNER_ID: i64 = 4_503_599_627_370_495;
const MAX_NEXT_ID: u64 = 1_000_000_000_000;
const MAX_TIME: i64 = 253_402_300_799; // last second of year 9999 UTC
const MAX_LABEL: usize = 180;
const HELP: &str = "Планировщик (локально, по умолчанию данные только в памяти; защищённое хранение включается отдельно. Не вводите пароли, токены и коды в названия/описания):\n/profile [alias] — выбрать личный профиль\n/profiles — профили\n/task_add <категория> <мин> <описание> — задача\n/tasks — открытые задачи\n/today — задачи на ближайшие 24 часа\n/category <категория> — задачи категории\n/resources — ручной инвентарь\n/resource_set <имя> <число> — указать остаток\n/resource_adjust <имя> <+/-число> — изменить остаток\n/task_done <id> — отметить вручную\n/task_cancel <id> — отменить\n/task_archive — убрать из активной истории завершённые/отменённые\n/report — сводка\n/audit — журнал действий\n/calc_time <мин> <бонус%> — время\n/calc_resources <цель> <запас> <в_час> — часы производства\n/calc_train <количество> <сек/ед> <очередей> — оценка\n/calc_overlap <началоД> <конецД> <началоБ> <конецБ> <both|?> — пересечение этапов, минуты от одного замера\nКатегории: construction, research, resources, troops, heroes, equipment, alliance, events, caravans, rewards, shield, reports.\nНе взаимодействует с игрой, не получает реальные показатели и не запускает отложенные действия. Все величины задаёте вы.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Category { Construction, Research, Resources, Troops, Heroes, Equipment, Alliance, Events, Caravans, Rewards, Shield, Reports }
impl Category {
    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "construction" => Self::Construction, "research" => Self::Research,
            "resources" => Self::Resources, "troops" => Self::Troops, "heroes" => Self::Heroes,
            "equipment" => Self::Equipment, "alliance" => Self::Alliance, "events" => Self::Events,
            "caravans" => Self::Caravans, "rewards" => Self::Rewards, "shield" => Self::Shield,
            "reports" => Self::Reports, _ => return None,
        })
    }
    fn name(self) -> &'static str { match self {
        Self::Construction=>"construction", Self::Research=>"research", Self::Resources=>"resources", Self::Troops=>"troops",
        Self::Heroes=>"heroes", Self::Equipment=>"equipment", Self::Alliance=>"alliance", Self::Events=>"events",
        Self::Caravans=>"caravans", Self::Rewards=>"rewards", Self::Shield=>"shield", Self::Reports=>"reports",
    } }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TaskState { Open, Done, Cancelled }
#[derive(Clone, PartialEq, Eq)]
struct Task { id:u64, category:Category, due:i64, label:String, state:TaskState }
#[derive(Clone, PartialEq, Eq)]
struct Audit { at:i64, action:&'static str, task:Option<u64> }
#[derive(Clone, Default, PartialEq, Eq)]
struct Profile { next_id:u64, tasks:Vec<Task>, audit:Vec<Audit>, resources:BTreeMap<String,u64> }
#[derive(Clone, PartialEq, Eq)]
struct Owner { selected:String, profiles:BTreeMap<String, Profile> }
impl Default for Owner {
    fn default()->Self { Self { selected:"default".into(), profiles:BTreeMap::from([("default".into(),Profile::default())]) } }
}
#[derive(Default)]
struct PlannerState {
    owners: BTreeMap<i64, Owner>,
    storage: Option<storage::Storage>,
}
#[derive(Default)]
pub struct LocalPlanner { state: Mutex<PlannerState> }
impl LocalPlanner {
    /// Open an explicitly selected private local file. Existing invalid or
    /// unsupported data is never overwritten or silently replaced by defaults.
    /// The memory-only `Default` remains available on every platform.
    pub fn open(path: &Path) -> Result<Self, ControlError> {
        let (storage, owners) = storage::Storage::open(path)?;
        Ok(Self { state: Mutex::new(PlannerState { owners, storage: Some(storage) }) })
    }
    /// Explicit Windows-only opt-in. The native backend is feature-gated
    /// pending CI validation. No file is written on unsupported builds.
    pub fn open_windows_default() -> Result<Self, ControlError> {
        #[cfg(all(windows, feature = "windows-storage"))]
        { Self::open(&storage::windows_default_path()?) }
        #[cfg(not(all(windows, feature = "windows-storage")))]
        { Err(ControlError::new("Secure Windows planner storage is unavailable in this build; use memory-only planning.")) }
    }
    /// Display the exact Windows app data path before asking for local consent.
    /// This does not create directories or files.
    pub fn windows_default_path() -> Result<std::path::PathBuf, ControlError> {
        #[cfg(all(windows, feature = "windows-storage"))]
        { storage::windows_default_path() }
        #[cfg(not(all(windows, feature = "windows-storage")))]
        { Err(ControlError::new("Secure Windows planner storage is unavailable in this build.")) }
    }
    pub fn is_persistent(&self) -> bool {
        self.state.lock().map(|state| state.storage.is_some()).unwrap_or(false)
    }
    // The local transport must verify user identity before invoking this extension.
    // Even then each key gets an independent owner/profile namespace.
    fn accepts_name(cmd:&str)->bool { matches!(cmd,"/plan"|"/profile"|"/profiles"|"/task_add"|"/tasks"|"/today"|"/category"|"/resources"|"/resource_set"|"/resource_adjust"|"/task_done"|"/task_cancel"|"/task_archive"|"/report"|"/audit"|"/calc_time"|"/calc_resources"|"/calc_train"|"/calc_overlap") || cmd.strip_prefix('/').and_then(Category::parse).is_some() }
    pub fn handle_at(&self, owner_id:i64, command:&str, now:i64)->Option<String> {
        let cmd=command.split_whitespace().next()?;
        if !Self::accepts_name(cmd) { return None; }
        if !(1..=MAX_OWNER_ID).contains(&owner_id) || !(0..=MAX_TIME).contains(&now) || command.len()>512 || command.chars().any(|c| c.is_control()) { return Some("Некорректная команда планировщика.".into()); }
        if cmd=="/plan" { return Some(format!("{HELP}\n\nТекущий режим: {}.",if self.is_persistent(){"локальный файл (Unix, явно включён)"}else{"только память"})); }
        if cmd.starts_with("/calc_") { return Some(calculator(command)); }
        self.apply_transaction(|owners| apply_command(owners, owner_id, command, cmd, now))
    }

    /// Check the exact local alias without changing selection or creating a
    /// record. The implicit default profile exists for a new local owner.
    pub fn has_profile(&self, owner_id:i64, alias:&str)->bool {
        if !(1..=MAX_OWNER_ID).contains(&owner_id) || !valid_alias(alias) { return false; }
        self.state.lock().map(|state| state.owners.get(&owner_id)
            .map_or(alias=="default", |owner| owner.profiles.contains_key(alias))).unwrap_or(false)
    }

    /// Local UI list of aliases, not exposed by the profile-scoped route.
    pub fn profile_aliases(&self, owner_id:i64)->Result<Vec<String>,ControlError>{
        if !(1..=MAX_OWNER_ID).contains(&owner_id){return Err(ControlError::new("Некорректный локальный ID владельца."));}
        let state=self.state.lock().map_err(|_|ControlError::new("Планировщик недоступен."))?;
        Ok(state.owners.get(&owner_id).map_or_else(||vec!["default".into()],|owner|owner.profiles.keys().cloned().collect()))
    }

    /// Apply only profile-scoped operations to an explicitly chosen existing
    /// local alias, never to the owner's currently selected profile. The caller
    /// must authenticate and authorize the mapping. Profile listing, switching,
    /// calculators and arbitrary commands are not part of this restricted API.
    /// No implicit profile creation except the ordinary implicit default.
    pub fn handle_profile_at(&self, owner_id:i64, alias:&str, command:&str, now:i64)->Option<String> {
        let cmd=command.split_whitespace().next()?;
        if !matches!(cmd,"/task_add"|"/tasks"|"/today"|"/category"|"/resources"|"/resource_set"|"/resource_adjust"|"/task_done"|"/task_cancel"|"/task_archive"|"/report"|"/audit") { return None; }
        if !(1..=MAX_OWNER_ID).contains(&owner_id) || !(0..=MAX_TIME).contains(&now) || !valid_alias(alias) || command.len()>512 || command.chars().any(|c|c.is_control()) {
            return Some("Некорректная команда профиля.".into());
        }
        self.apply_transaction(|owners| apply_scoped_command(owners, owner_id, alias, command, cmd, now))
    }

    fn apply_transaction<F>(&self, apply:F)->Option<String> where F:FnOnce(&mut BTreeMap<i64,Owner>)->Option<String> {
        let mut state=match self.state.lock(){Ok(v)=>v,Err(_)=>return Some("Планировщик недоступен.".into())};
        if state.storage.is_none() { return apply(&mut state.owners); }
        // Scoped and ordinary mutations share the exact same atomic commit rule.
        let mut candidate=state.owners.clone();
        let reply=apply(&mut candidate);
        if candidate!=state.owners {
            let saved=state.storage.as_mut().expect("storage checked").save(&candidate);
            if saved.is_err() {
                return Some("Не удалось сохранить локальный файл. Изменения не применены; состояние этой сессии не изменено. Проверьте файл и его права локально.".into());
            }
            state.owners=candidate;
        }
        reply
    }
}
fn apply_command(owners: &mut BTreeMap<i64, Owner>, owner_id:i64, command:&str, cmd:&str, now:i64)->Option<String> {
    if let Some(owner) = owners.get_mut(&owner_id) { return apply_owner_command(owner, command, cmd, now); }
    if owners.len()>=MAX_OWNERS { return Some("Достигнут локальный лимит профилей владельцев.".into()); }
    // No persistent owner record is created by a read-only/invalid command.
    let mut owner=Owner::default();
    let reply=apply_owner_command(&mut owner,command,cmd,now);
    if owner!=Owner::default() { owners.insert(owner_id,owner); }
    reply
}
fn apply_owner_command(owner:&mut Owner, command:&str, cmd:&str, now:i64)->Option<String> {
        let args:Vec<&str>=command.split_whitespace().collect();
        if cmd=="/profiles" && args.len()==1 {
            let list=owner.profiles.keys().map(|name| if *name==owner.selected {format!("* {name}")}else{name.clone()}).collect::<Vec<_>>().join("\n");
            return Some(format!("Ваши локальные профили:\n{list}"));
        }
        if cmd=="/profile" {
            if args.len()==1 {return Some(format!("Активный профиль: {}",owner.selected));}
            if args.len()!=2 || !valid_alias(args[1]) {return Some("Использование: /profile <1–24 латинских букв, цифр, - или _>. Это локальный псевдоним, не игровой логин.".into());}
            if !owner.profiles.contains_key(args[1]) && owner.profiles.len()>=MAX_PROFILES {return Some("Лимит локальных профилей достигнут.".into());}
            owner.profiles.entry(args[1].into()).or_default();owner.selected=args[1].into();
            return Some(format!("Выбран локальный профиль: {}",owner.selected));
        }
        let selected=owner.selected.clone();
        let profile=owner.profiles.get_mut(&selected).expect("owned selected profile exists");
        apply_profile_command(profile,&selected,&args,cmd,now)
}
fn apply_scoped_command(owners:&mut BTreeMap<i64,Owner>,owner_id:i64,alias:&str,command:&str,cmd:&str,now:i64)->Option<String> {
    let args:Vec<&str>=command.split_whitespace().collect();
    if let Some(owner)=owners.get_mut(&owner_id) {
        let Some(profile)=owner.profiles.get_mut(alias) else { return Some("Связанный профиль недоступен.".into()); };
        return apply_profile_command(profile,alias,&args,cmd,now);
    }
    if alias!="default" { return Some("Связанный профиль недоступен.".into()); }
    if owners.len()>=MAX_OWNERS { return Some("Достигнут локальный лимит профилей владельцев.".into()); }
    let mut owner=Owner::default();
    let profile=owner.profiles.get_mut(alias).expect("implicit default profile exists");
    let reply=apply_profile_command(profile,alias,&args,cmd,now);
    if owner!=Owner::default() { owners.insert(owner_id,owner); }
    reply
}
fn apply_profile_command(profile:&mut Profile,selected:&str,args:&[&str],cmd:&str,now:i64)->Option<String> {
        let reply=match cmd {
            "/task_add" => add_task(profile, args, now),
            "/tasks" if args.len()==1 => list_tasks(profile, selected, now, None, false),
            "/today" if args.len()==1 => list_tasks(profile, selected, now, None, true),
            "/category" if args.len()==2 => match Category::parse(args[1]) {Some(category)=>list_tasks(profile,selected,now,Some(category),false),None=>"Неизвестная категория, см. /plan.".into()},
            "/resources" if args.len()==1 => resource_list(profile,selected),
            "/resource_set"|"/resource_adjust" => resource_change(profile,args,now,cmd=="/resource_adjust"),
            "/task_archive" if args.len()==1 => {let before=profile.tasks.len(); profile.tasks.retain(|t|t.state==TaskState::Open);let removed=before-profile.tasks.len();audit(profile,now,"tasks_archived",None);format!("Завершённых/отменённых задач убрано: {removed}. Открытые сохранены.")},
            "/task_done"|"/task_cancel" => finish(profile,args,now,if cmd=="/task_done"{TaskState::Done}else{TaskState::Cancelled}),
            "/report" if args.len()==1 => {
                let mut counts=[0usize;3];for task in &profile.tasks { counts[match task.state {TaskState::Open=>0,TaskState::Done=>1,TaskState::Cancelled=>2}]+=1; }
                format!("Профиль {selected}. Открыто: {}; выполнено вручную: {}; отменено: {}.",counts[0],counts[1],counts[2])
            },
            "/audit" if args.len()==1 => {
                let lines=profile.audit.iter().rev().take(10).map(|a|match a.task {Some(id)=>format!("UTC {} | {} | #{}",a.at,a.action,id),None=>format!("UTC {} | {}",a.at,a.action)}).collect::<Vec<_>>();
                if lines.is_empty(){"Журнал пуст.".into()}else{format!("Локальный журнал (секунды Unix):\n{}",lines.join("\n"))}
            },
            other if args.len()==1 && other.strip_prefix('/').and_then(Category::parse).is_some()=>list_tasks(profile,selected,now,other.strip_prefix('/').and_then(Category::parse),false),
            _=>"Используйте /plan для списка команд.".into(),
        };
        Some(reply)
}
impl BotExtension for LocalPlanner {
    fn accepts(&self, command_name:&str)->bool { Self::accepts_name(command_name) }
    fn handle(&self, owner_id:i64, command:&str)->Option<String> {
        let now=SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs().min(i64::MAX as u64) as i64;
        self.handle_at(owner_id,command,now)
    }
    fn help(&self)->Option<&str> {Some(HELP)}
}
fn valid_label(value:&str)->bool { !value.is_empty() && value.len()<=MAX_LABEL && value.trim()==value && !value.chars().any(|c|c.is_control()) }
fn valid_alias(value:&str)->bool { !value.is_empty() && value.len()<=24 && value.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_') }
fn positive(raw:&str,max:u64)->Option<u64> { if !raw.bytes().all(|b|b.is_ascii_digit())||raw.is_empty(){return None;} let x=raw.parse::<u64>().ok()?; (x>0&&x<=max).then_some(x) }
fn nonnegative(raw:&str,max:u64)->Option<u64> {if !raw.bytes().all(|b|b.is_ascii_digit())||raw.is_empty(){return None;} let x=raw.parse::<u64>().ok()?;(x<=max).then_some(x)}
fn audit(profile:&mut Profile,at:i64,action:&'static str,task:Option<u64>) { if profile.audit.len()>=MAX_AUDIT{profile.audit.remove(0);}profile.audit.push(Audit{at,action,task}); }
fn add_task(p:&mut Profile,args:&[&str],now:i64)->String {
    if args.len()<4 {return "Использование: /task_add <категория> <минуты 1–43200> <описание>".into();}
    let Some(category)=Category::parse(args[1]) else {return "Неизвестная категория, см. /plan.".into();};
    let Some(minutes)=positive(args[2],43_200) else {return "Минуты: целое 1–43200.".into();};
    let label=args[3..].join(" ");if !valid_label(&label) {return "Описание должно содержать 1–180 байт без управляющих символов.".into();}
    if p.tasks.len()>=MAX_TASKS {return "Лимит 100 задач для локального профиля достигнут.".into();}
    let Some(id)=p.next_id.checked_add(1).filter(|id|*id<=MAX_NEXT_ID) else {return "Исчерпан локальный диапазон номеров задач.".into();};
    let Some(due)=now.checked_add((minutes*60) as i64).filter(|due|*due<=MAX_TIME) else {return "Срок задачи выходит за допустимый диапазон.".into();};
    p.next_id=id;
    p.tasks.push(Task{id,category,due,label,state:TaskState::Open});audit(p,now,"task_created",Some(id));
    format!("Задача #{id} ({}) запланирована через {minutes} мин. Действия в игре не выполняются.",category.name())
}
fn list_tasks(p:&Profile,name:&str,now:i64,category:Option<Category>,today:bool)->String {
    let mut tasks=p.tasks.iter().filter(|t|t.state==TaskState::Open && category.is_none_or(|c|t.category==c) && (!today || t.due<=now.saturating_add(86_400))).collect::<Vec<_>>();tasks.sort_by_key(|t|(t.due,t.id));let total=tasks.len();
    let lines=tasks.into_iter().take(12).map(|t|{let remaining=t.due.saturating_sub(now);let status=if remaining<=0{"срок наступил".into()}else{format!("через {} мин",(remaining+59)/60)};format!("#{} [{}] {} — {}",t.id,t.category.name(),t.label,status)}).collect::<Vec<_>>();
    if lines.is_empty(){format!("Профиль {name}: открытых задач нет.")}else{format!("Профиль {name}: {total} открытых задач (до 12 ближайших)\n{}",lines.join("\n"))}
}
fn resource_list(p:&Profile,name:&str)->String {
    let lines=p.resources.iter().map(|(key,value)|format!("{key}: {value}")).collect::<Vec<_>>();
    // Inventory is explicitly user-entered, not an observed in-game balance.
    if lines.is_empty(){format!("Профиль {name}: ручной инвентарь пуст. /resource_set <имя> <число>")}else{format!("Профиль {name}: введённые вами остатки (не live-данные)\n{}",lines.join("\n"))}
}
fn resource_change(p:&mut Profile,args:&[&str],now:i64,adjust:bool)->String {
    if args.len()!=3 || !valid_alias(args[1]) {return "Использование: /resource_set grain 100 или /resource_adjust grain -20. Имя 1–24 латинских букв/цифр, -/_.".into();}
    let key=args[1];
    if !p.resources.contains_key(key)&&p.resources.len()>=MAX_RESOURCES{return "Лимит 32 ручных ресурсов достигнут.".into();}
    let old=p.resources.get(key).copied().unwrap_or(0);
    let value=if adjust {
        let raw=args[2];let Some(sign)=raw.as_bytes().first().copied() else{return "Изменение укажите с + или -.".into();};
        if sign!=b'+'&&sign!=b'-' {return "Изменение укажите с + или -.".into();}
        let Some(delta)=positive(&raw[1..],MAX_RESOURCE_AMOUNT) else{return "Некорректное изменение.".into();};
        let result=if sign==b'+'{old.checked_add(delta)}else{old.checked_sub(delta)};
        let Some(result)=result.filter(|v|*v<=MAX_RESOURCE_AMOUNT) else{return "Остаток вышел бы за допустимые пределы; изменение не сохранено.".into();};result
    }else{
        let Some(result)=nonnegative(args[2],MAX_RESOURCE_AMOUNT)else{return "Остаток: целое 0–1000000000000.".into();};result
    };
    p.resources.insert(key.into(),value);audit(p,now,if adjust{"resource_adjusted"}else{"resource_set"},None);
    format!("Введённый остаток {key}: {value}. Не изменяет игру.")
}
fn finish(p:&mut Profile,args:&[&str],now:i64,state:TaskState)->String {
    if args.len()!=2{return "Нужен номер задачи (см. /tasks).".into();}
    let Some(id)=positive(args[1],u64::MAX) else{return "Некорректный номер.".into();};
    let Some(task)=p.tasks.iter_mut().find(|t|t.id==id && t.state==TaskState::Open) else{return "Открытая задача не найдена в активном профиле.".into();};task.state=state;
    audit(p,now,if state==TaskState::Done{"task_done"}else{"task_cancelled"},Some(id));format!("Задача #{id}: {}.",if state==TaskState::Done{"отмечена выполненной вручную"}else{"отменена"})
}
fn calculator(command:&str)->String {
    let args:Vec<&str>=command.split_whitespace().collect();
    let invalid="Проверьте числовые параметры (см. /plan).";
    match args.as_slice(){
        ["/calc_overlap",tail @ ..]=>event_window::compare(tail).unwrap_or_else(String::from),
        ["/calc_time", minutes, speed] => {
            let (Some(minutes),Some(speed))=(positive(minutes,10_000_000),nonnegative(speed,10_000))else{return invalid.into();};
            let seconds=(minutes*6000).div_ceil(100+speed);format!("Оценка: {} ч {} мин {} сек (базовое время / (1 + бонус скорости)).",seconds/3600,(seconds%3600)/60,seconds%60)
        },
        ["/calc_resources",target,stock,rate]=>{
            let (Some(t),Some(s),Some(r))=(nonnegative(target,1_000_000_000_000),nonnegative(stock,1_000_000_000_000),positive(rate,1_000_000_000_000))else{return invalid.into();};
            let deficit=t.saturating_sub(s);let minutes=(deficit*60).div_ceil(r);format!("Не хватает: {deficit}; при заданной постоянной скорости: {} ч {} мин.",minutes/60,minutes%60)
        },
        ["/calc_train",count,seconds,queues]=>{
            let (Some(c),Some(s),Some(q))=(positive(count,1_000_000),positive(seconds,1_000_000),positive(queues,100))else{return invalid.into();};
            let sec=c.div_ceil(q)*s;format!("Оценка равномерных независимых очередей: {} ч {} мин {} сек. Не учитывает ограничения игры.",sec/3600,(sec%3600)/60,sec%60)
        },_=>invalid.into(),
    }
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn owner_and_profile_isolation(){let p=LocalPlanner::default();assert!(p.handle_at(1,"/profile alpha",10).unwrap().contains("alpha"));p.handle_at(1,"/task_add construction 30 Upgrade lab",10);assert!(p.handle_at(1,"/tasks",20).unwrap().contains("Upgrade lab"));assert!(!p.handle_at(2,"/tasks",20).unwrap().contains("Upgrade lab"));p.handle_at(1,"/profile beta",20);assert!(!p.handle_at(1,"/tasks",20).unwrap().contains("Upgrade lab"));assert!(p.handle_at(1,"/task_done 1",20).unwrap().contains("не найдена"));p.handle_at(1,"/profile alpha",20);assert!(p.handle_at(1,"/task_done 1",20).unwrap().contains("выполненной"));assert!(p.handle_at(1,"/report",20).unwrap().contains("выполнено вручную: 1"));}
    #[test] fn unknown_cmd_and_bad_input(){let p=LocalPlanner::default();assert!(p.handle_at(1,"/screen",0).is_none());assert!(p.handle_at(-1,"/tasks",0).unwrap().contains("Некорректная"));assert!(p.handle_at(1,"/task_add fake 1 foo",10).unwrap().contains("Неизвестная"));assert!(p.handle_at(1,"/task_add research 0 foo",10).unwrap().contains("Минуты"));assert!(p.handle_at(1,"/profiles",10).unwrap().contains("default"));}
    #[test] fn due_and_audit(){let p=LocalPlanner::default();p.handle_at(1,"/task_add shield 1 Renew manually",100);assert!(p.handle_at(1,"/tasks",160).unwrap().contains("срок наступил"));assert!(p.handle_at(1,"/task_cancel 1",161).unwrap().contains("отменена"));assert!(p.handle_at(1,"/audit",200).unwrap().contains("task_cancelled"));assert!(!p.handle_at(1,"/audit",200).unwrap().contains("Renew manually"));}
    #[test] fn category_and_inventory_are_owner_scoped(){let p=LocalPlanner::default();p.handle_at(1,"/task_add construction 15 Build",100);p.handle_at(1,"/task_add heroes 2880 Hero",100);assert!(p.handle_at(1,"/construction",100).unwrap().contains("Build"));assert!(!p.handle_at(1,"/today",100).unwrap().contains("Hero"));assert!(p.handle_at(1,"/resource_set grain 100",100).unwrap().contains("100"));assert!(p.handle_at(1,"/resource_adjust grain -20",101).unwrap().contains("80"));assert!(p.handle_at(1,"/resource_adjust grain -81",101).unwrap().contains("не сохранено"));assert!(p.handle_at(1,"/resources",101).unwrap().contains("grain: 80"));assert!(!p.handle_at(2,"/resources",101).unwrap().contains("grain"));p.handle_at(1,"/profile second",101);assert!(!p.handle_at(1,"/resources",101).unwrap().contains("grain"));}
    #[test] fn archive_does_not_remove_open_tasks(){let p=LocalPlanner::default();p.handle_at(1,"/task_add shield 10 Keep",0);p.handle_at(1,"/task_add rewards 5 Complete",0);p.handle_at(1,"/task_done 2",1);assert!(p.handle_at(1,"/task_archive",2).unwrap().contains("1"));assert!(p.handle_at(1,"/tasks",2).unwrap().contains("Keep"));assert!(!p.handle_at(1,"/tasks",2).unwrap().contains("Complete"));}
    #[test] fn explicit_profile_scope_does_not_move_selection_or_list_other_aliases(){
        let p=LocalPlanner::default();p.handle_at(1,"/profile alpha",1);p.handle_at(1,"/task_add construction 1 AlphaOnly",1);
        p.handle_at(1,"/profile beta",1);p.handle_at(1,"/task_add research 1 BetaOnly",1);
        assert!(p.has_profile(1,"alpha"));assert!(!p.has_profile(1,"missing"));assert!(!p.has_profile(2,"alpha"));
        assert!(p.handle_profile_at(1,"alpha","/tasks",2).unwrap().contains("AlphaOnly"));
        assert!(!p.handle_profile_at(1,"alpha","/tasks",2).unwrap().contains("BetaOnly"));
        assert!(p.handle_profile_at(1,"alpha","/resource_set grain 123",3).unwrap().contains("123"));
        assert!(p.handle_at(1,"/profile",3).unwrap().contains("beta"));
        assert!(!p.handle_at(1,"/resources",3).unwrap().contains("grain: 123"));
        for blocked in ["/profiles","/profile beta","/plan","/calc_time 60 100"] {assert!(p.handle_profile_at(1,"alpha",blocked,4).is_none());}
        assert!(p.handle_profile_at(1,"missing","/task_add resources 1 No",4).unwrap().contains("недоступен"));
        assert!(!p.has_profile(1,"missing"));
        p.handle_at(1,"/profile alpha",4);assert!(p.handle_at(1,"/resources",4).unwrap().contains("grain: 123"));
    }
    #[test] fn explicit_default_profile_scope_has_no_read_side_effect(){
        let p=LocalPlanner::default();assert!(p.has_profile(1,"default"));assert!(p.handle_profile_at(1,"default","/tasks",1).unwrap().contains("нет"));
        assert!(p.state.lock().unwrap().owners.is_empty());
        assert!(p.handle_profile_at(1,"default","/task_add construction 1 First",2).unwrap().contains("#1"));
        assert!(p.handle_at(1,"/tasks",3).unwrap().contains("First"));
        assert!(!p.handle_at(2,"/tasks",3).unwrap().contains("First"));
    }
    #[test] fn calculations(){let p=LocalPlanner::default();assert!(p.handle_at(1,"/calc_time 60 100",0).unwrap().contains("0 ч 30 мин"));assert!(p.handle_at(1,"/calc_resources 200 50 100",0).unwrap().contains("1 ч 30 мин"));assert!(p.handle_at(1,"/calc_train 100 30 2",0).unwrap().contains("0 ч 25 мин"));assert!(p.handle_at(1,"/calc_resources 100 200 10",0).unwrap().contains("Не хватает: 0"));}
}
