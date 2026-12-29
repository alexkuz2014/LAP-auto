//! Explicit, revocable one-profile local-to-Telegram route. No credentials,
//! tracker key, owner-wide reminders or device actions are shared.
use lap_core::{BotExtension, ControlError};
use lap_planner::LocalPlanner;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime,UNIX_EPOCH};

const MAX_OWNER_ID:i64=4_503_599_627_370_495;
const MAX_AUTHORIZED:usize=64;
const MAX_TIME:i64=253_402_300_799;
const HELP:&str="Связанный локальный профиль (только при отдельном локальном разрешении):\n/linked — состояние доступа\n/linked_tasks /linked_today\n/linked_category <категория>\n/linked_task_add <категория> <мин> <описание>\n/linked_task_done <id> /linked_task_cancel <id>\n/linked_task_archive\n/linked_resources\n/linked_resource_set <имя> <число>\n/linked_resource_adjust <имя> <+/-число>\n/linked_report /linked_audit\nТолько один явно выбранный профиль. Другие профили, напоминания, ключи и игровые действия недоступны. Привязка отзывается локально.";
const NOT_LINKED:&str="Связанный локальный профиль недоступен для этого пользователя.";

fn invalid(message:&'static str)->ControlError{ControlError::new(message)}
fn valid_owner(id:i64)->bool{(1..=MAX_OWNER_ID).contains(&id)}
fn valid_alias(alias:&str)->bool{!alias.is_empty()&&alias.len()<=24&&alias.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_'||b==b'-')}
fn validate_allowlist(ids:&BTreeSet<i64>)->Result<(),ControlError>{
    if ids.len()>MAX_AUTHORIZED||ids.iter().any(|id|!valid_owner(*id)){return Err(invalid("Некорректный локальный список разрешённых Telegram ID."));}Ok(())
}

/// Local UI only. Never return this entire mapping to another Telegram user.
#[derive(Clone,PartialEq,Eq)]
pub struct ProfileLink { pub telegram_owner_id:i64, pub local_alias:String }
struct LinkState { authorized:BTreeSet<i64>, mapping:Option<ProfileLink>, closed:bool }

/// One bot session owns this object, initially unlinked. The bound local planner
/// and local owner ID must be an independent desktop namespace. Only an explicit
/// local UI decision can link one existing profile to one authorized ID. New bot
/// sessions construct new instances and close the previous one.
pub struct LocalProfileLink {
    planner:Arc<LocalPlanner>,
    local_owner_id:i64,
    state:Mutex<LinkState>,
}
impl LocalProfileLink {
    pub fn new(planner:Arc<LocalPlanner>,local_owner_id:i64,authorized:BTreeSet<i64>)->Result<Self,ControlError>{
        if !valid_owner(local_owner_id){return Err(invalid("Недопустимый локальный ID владельца."));}
        validate_allowlist(&authorized)?;
        Ok(Self{planner,local_owner_id,state:Mutex::new(LinkState{authorized,mapping:None,closed:false})})
    }
    /// Explicit local consent. Discovery alone and allowlist membership never
    /// create a link. Different mapping requires unlinking first.
    pub fn link_profile(&self,telegram_owner_id:i64,local_alias:&str)->Result<(),ControlError>{
        if !valid_owner(telegram_owner_id)||!valid_alias(local_alias){return Err(invalid("Некорректный ID или локальный псевдоним."));}
        let mut state=self.state.lock().map_err(|_|invalid("Связь профиля недоступна."))?;
        if state.closed{return Err(invalid("Сессия связи закрыта."));}
        if !state.authorized.contains(&telegram_owner_id){return Err(invalid("Telegram ID отсутствует в текущем allowlist."));}
        if !self.planner.has_profile(self.local_owner_id,local_alias){return Err(invalid("Выбранный локальный профиль не существует."));}
        if let Some(mapping)=&state.mapping {
            if mapping.telegram_owner_id==telegram_owner_id&&mapping.local_alias==local_alias{return Ok(());}
            return Err(invalid("Сначала явно отвяжите текущий профиль."));
        }
        state.mapping=Some(ProfileLink{telegram_owner_id,local_alias:local_alias.into()});Ok(())
    }
    pub fn linked_profile(&self)->Result<Option<ProfileLink>,ControlError>{
        let state=self.state.lock().map_err(|_|invalid("Связь профиля недоступна."))?;
        Ok(state.mapping.clone())
    }
    /// Revocation waits for a currently executing local scoped action to finish.
    /// After return no subsequent linked action may execute until explicit link.
    pub fn unlink(&self)->Result<bool,ControlError>{
        let mut state=self.state.lock().map_err(|_|invalid("Связь профиля недоступна."))?;
        Ok(state.mapping.take().is_some())
    }
    /// Any change to the authorized identity set revokes the mapping. Re-adding
    /// a previously removed ID never silently restores access.
    pub fn replace_allowlist(&self,authorized:BTreeSet<i64>)->Result<(),ControlError>{
        validate_allowlist(&authorized)?;
        let mut state=self.state.lock().map_err(|_|invalid("Связь профиля недоступна."))?;
        if state.closed{return Err(invalid("Сессия связи закрыта."));}
        if state.authorized!=authorized{state.mapping=None;state.authorized=authorized;}
        Ok(())
    }
    /// Permanently revoke this router, e.g. when stopping/restarting the bot.
    pub fn close_session(&self)->Result<(),ControlError>{
        let mut state=self.state.lock().map_err(|_|invalid("Связь профиля недоступна."))?;
        state.mapping=None;state.authorized.clear();state.closed=true;Ok(())
    }
    fn command_name(head:&str)->Option<&'static str>{Some(match head{
        "/linked_tasks"=>"/tasks","/linked_today"=>"/today","/linked_category"=>"/category",
        "/linked_task_add"=>"/task_add","/linked_task_done"=>"/task_done","/linked_task_cancel"=>"/task_cancel",
        "/linked_task_archive"=>"/task_archive","/linked_resources"=>"/resources","/linked_resource_set"=>"/resource_set","/linked_resource_adjust"=>"/resource_adjust","/linked_report"=>"/report","/linked_audit"=>"/audit",
        _=>return None,
    })}
    fn accepts_name(head:&str)->bool{head=="/linked"||Self::command_name(head).is_some()}
    /// Only call from the existing authenticated private Telegram dispatcher.
    /// Scoped profile operations do not list or switch aliases. This lock spans
    /// the authorized local planner action, so unlink cannot race a later action.
    pub fn handle_at(&self,telegram_owner_id:i64,command:&str,now:i64)->Option<String>{
        let head=command.split_whitespace().next()?;if !Self::accepts_name(head){return None;}
        if !valid_owner(telegram_owner_id)||!(0..=MAX_TIME).contains(&now)||command.len()>512||command.chars().any(|c|c.is_control()){return Some(NOT_LINKED.into());}
        let state=match self.state.lock(){Ok(s)=>s,Err(_)=>return Some(NOT_LINKED.into())};
        let Some(mapping)=state.mapping.as_ref().filter(|m|!state.closed&&m.telegram_owner_id==telegram_owner_id&&state.authorized.contains(&telegram_owner_id)) else {return Some(NOT_LINKED.into());};
        if head=="/linked" {
            if command.split_whitespace().count()!=1{return Some(HELP.into());}
            return Some(format!("Связан ровно один локальный профиль: {}.\n\n{HELP}",mapping.local_alias));
        }
        let base=Self::command_name(head)?;
        // The only forwarded verb is from a fixed whitelist. User arguments are
        // parsed and bounded by the dedicated profile-scoped planner entry point.
        let tail=command.trim_start().strip_prefix(head)?.trim_start();
        let local=if tail.is_empty(){base.to_owned()}else{format!("{base} {tail}")};
        self.planner.handle_profile_at(self.local_owner_id,&mapping.local_alias,&local,now).or_else(||Some(NOT_LINKED.into()))
    }
}
impl BotExtension for LocalProfileLink {
    fn accepts(&self,name:&str)->bool{Self::accepts_name(name)}
    fn help(&self)->Option<&str>{Some(HELP)}
    fn handle(&self,owner_id:i64,command:&str)->Option<String>{
        if !Self::accepts_name(command.split_whitespace().next()?){return None;}
        let now=SystemTime::now().duration_since(UNIX_EPOCH).ok().and_then(|d|i64::try_from(d.as_secs()).ok());
        match now{Some(now)=>self.handle_at(owner_id,command,now),None=>Some(NOT_LINKED.into())}
    }
}

#[cfg(test)]
mod tests;
