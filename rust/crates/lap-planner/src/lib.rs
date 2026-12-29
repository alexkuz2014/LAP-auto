//! Offline, owner-scoped planning. No game API, credentials, or device actions.
use lap_core::BotExtension;
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_PROFILES: usize = 12;
const MAX_TASKS: usize = 100;
const MAX_AUDIT: usize = 50;
const MAX_OWNERS: usize = 64;
const HELP: &str = "Планировщик (локально, данные исчезают при остановке):\n/profile [alias] — выбрать личный профиль\n/profiles — профили\n/task_add <категория> <мин> <описание> — задача\n/tasks — открытые задачи\n/task_done <id> — отметить вручную\n/task_cancel <id> — отменить\n/report — сводка\n/audit — журнал действий\n/calc_time <мин> <бонус%> — время\n/calc_resources <цель> <запас> <в_час> — часы производства\n/calc_train <количество> <сек/ед> <очередей> — оценка\nКатегории: construction, research, resources, troops, heroes, equipment, alliance, events, caravans, rewards, shield, reports.\nНе взаимодействует с игрой, не получает реальные показатели и не запускает отложенные действия. Все величины задаёте вы.";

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
struct Task { id:u64, category:Category, due:i64, label:String, state:TaskState }
struct Audit { at:i64, action:&'static str, task:Option<u64> }
#[derive(Default)]
struct Profile { next_id:u64, tasks:Vec<Task>, audit:Vec<Audit> }
struct Owner { selected:String, profiles:BTreeMap<String, Profile> }
impl Default for Owner {
    fn default()->Self { Self { selected:"default".into(), profiles:BTreeMap::from([("default".into(),Profile::default())]) } }
}
#[derive(Default)]
pub struct LocalPlanner { owners:Mutex<BTreeMap<i64,Owner>> }
impl LocalPlanner {
    // The local transport must verify user identity before invoking this extension.
    // Even then each key gets an independent owner/profile namespace.
    pub fn handle_at(&self, owner_id:i64, command:&str, now:i64)->Option<String> {
        let cmd=command.split_whitespace().next()?;
        if !matches!(cmd,"/plan"|"/profile"|"/profiles"|"/task_add"|"/tasks"|"/task_done"|"/task_cancel"|"/report"|"/audit"|"/calc_time"|"/calc_resources"|"/calc_train") { return None; }
        if owner_id<=0 || now<0 || command.len()>512 || command.chars().any(|c| c.is_control()) { return Some("Некорректная команда планировщика.".into()); }
        if cmd=="/plan" { return Some(HELP.into()); }
        if cmd.starts_with("/calc_") { return Some(calculator(command)); }
        let mut owners=match self.owners.lock(){Ok(v)=>v,Err(_)=>return Some("Планировщик недоступен.".into())};
        if !owners.contains_key(&owner_id) && owners.len()>=MAX_OWNERS { return Some("Достигнут локальный лимит профилей владельцев.".into()); }
        let owner=owners.entry(owner_id).or_default();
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
        let reply=match cmd {
            "/task_add" => add_task(profile, &args, now),
            "/tasks" if args.len()==1 => list_tasks(profile, &selected, now),
            "/task_done"|"/task_cancel" => finish(profile,&args,now,if cmd=="/task_done"{TaskState::Done}else{TaskState::Cancelled}),
            "/report" if args.len()==1 => {
                let mut counts=[0usize;3];for task in &profile.tasks { counts[match task.state {TaskState::Open=>0,TaskState::Done=>1,TaskState::Cancelled=>2}]+=1; }
                format!("Профиль {selected}. Открыто: {}; выполнено вручную: {}; отменено: {}.",counts[0],counts[1],counts[2])
            },
            "/audit" if args.len()==1 => {
                let lines=profile.audit.iter().rev().take(10).map(|a|match a.task {Some(id)=>format!("UTC {} | {} | #{}",a.at,a.action,id),None=>format!("UTC {} | {}",a.at,a.action)}).collect::<Vec<_>>();
                if lines.is_empty(){"Журнал пуст.".into()}else{format!("Локальный журнал (секунды Unix):\n{}",lines.join("\n"))}
            },
            _=>"Используйте /plan для списка команд.".into(),
        };
        Some(reply)
    }
}
impl BotExtension for LocalPlanner {
    fn accepts(&self, command_name:&str)->bool { matches!(command_name,"/plan"|"/profile"|"/profiles"|"/task_add"|"/tasks"|"/task_done"|"/task_cancel"|"/report"|"/audit"|"/calc_time"|"/calc_resources"|"/calc_train") }
    fn handle(&self, owner_id:i64, command:&str)->Option<String> {
        let now=SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs().min(i64::MAX as u64) as i64;
        self.handle_at(owner_id,command,now)
    }
    fn help(&self)->Option<&str> {Some(HELP)}
}
fn valid_alias(value:&str)->bool { !value.is_empty() && value.len()<=24 && value.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_') }
fn positive(raw:&str,max:u64)->Option<u64> { if !raw.bytes().all(|b|b.is_ascii_digit())||raw.is_empty(){return None;} let x=raw.parse::<u64>().ok()?; (x>0&&x<=max).then_some(x) }
fn nonnegative(raw:&str,max:u64)->Option<u64> {if !raw.bytes().all(|b|b.is_ascii_digit())||raw.is_empty(){return None;} let x=raw.parse::<u64>().ok()?;(x<=max).then_some(x)}
fn audit(profile:&mut Profile,at:i64,action:&'static str,task:Option<u64>) { if profile.audit.len()>=MAX_AUDIT{profile.audit.remove(0);}profile.audit.push(Audit{at,action,task}); }
fn add_task(p:&mut Profile,args:&[&str],now:i64)->String {
    if args.len()<4 {return "Использование: /task_add <категория> <минуты 1–43200> <описание>".into();}
    let Some(category)=Category::parse(args[1]) else {return "Неизвестная категория, см. /plan.".into();};
    let Some(minutes)=positive(args[2],43_200) else {return "Минуты: целое 1–43200.".into();};
    let label=args[3..].join(" ");if label.len()>180 {return "Описание слишком длинное (максимум 180 байт).".into();}
    if p.tasks.len()>=MAX_TASKS {return "Лимит 100 задач для локального профиля достигнут.".into();}
    p.next_id+=1;let id=p.next_id;let due=now.saturating_add((minutes*60) as i64);
    p.tasks.push(Task{id,category,due,label,state:TaskState::Open});audit(p,now,"task_created",Some(id));
    format!("Задача #{id} ({}) запланирована через {minutes} мин. Действия в игре не выполняются.",category.name())
}
fn list_tasks(p:&Profile,name:&str,now:i64)->String {
    let mut tasks=p.tasks.iter().filter(|t|t.state==TaskState::Open).collect::<Vec<_>>();tasks.sort_by_key(|t|(t.due,t.id));let total=tasks.len();
    let lines=tasks.into_iter().take(12).map(|t|{let remaining=t.due.saturating_sub(now);let status=if remaining<=0{"срок наступил".into()}else{format!("через {} мин",(remaining+59)/60)};format!("#{} [{}] {} — {}",t.id,t.category.name(),t.label,status)}).collect::<Vec<_>>();
    if lines.is_empty(){format!("Профиль {name}: открытых задач нет.")}else{format!("Профиль {name}: {total} открытых задач (до 12 ближайших)\n{}",lines.join("\n"))}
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
    #[test] fn calculations(){let p=LocalPlanner::default();assert!(p.handle_at(1,"/calc_time 60 100",0).unwrap().contains("0 ч 30 мин"));assert!(p.handle_at(1,"/calc_resources 200 50 100",0).unwrap().contains("1 ч 30 мин"));assert!(p.handle_at(1,"/calc_train 100 30 2",0).unwrap().contains("0 ч 25 мин"));assert!(p.handle_at(1,"/calc_resources 100 200 10",0).unwrap().contains("Не хватает: 0"));}
}
