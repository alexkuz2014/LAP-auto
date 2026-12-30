//! Manual, single-profile interchange. Never read or write a file here.
//! This is not a storage backend, a Telegram command or a whole-owner snapshot.
use super::{decode_profile, DiskProfile, DiskResource, DiskTask, SCHEMA_VERSION};
use crate::{valid_alias, ControlError, LocalPlanner, Owner, Profile, TaskState, MAX_OWNERS, MAX_OWNER_ID, MAX_PROFILES};
use serde::{Deserialize, Serialize};

pub const MAX_TRANSFER_BYTES: usize = 96 * 1024;
const FORMAT: &str = "lap-auto/profile";
fn error(message: &'static str) -> ControlError { ControlError::new(message) }
fn invalid() -> ControlError { error("Это не поддерживаемая копия профиля LAP-auto. Текущий план не изменён.") }

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Transfer {
    format: String, version: u8, profile: String, next_id: u64,
    tasks: Vec<DiskTask>, resources: Vec<DiskResource>,
}

/// Validated, bounded data displayed before an explicit import. Retains the
/// validated value, not a path that would be read a second time on confirmation.
pub struct PortablePlan { alias: String, data: Profile }
impl PortablePlan {
    pub fn read(bytes: &[u8]) -> Result<Self, ControlError> {
        if bytes.len() > MAX_TRANSFER_BYTES { return Err(invalid()); }
        let file: Transfer = serde_json::from_slice(bytes).map_err(|_| invalid())?;
        if file.version != 1 || file.format != FORMAT { return Err(invalid()); }
        // Exactly the same ID, bounds, alias, text and uniqueness rules as the
        // existing persistent snapshot. The user-chosen transfer has NO audit log.
        let (alias, data) = decode_profile(DiskProfile {
            name: file.profile, next_id: file.next_id, tasks: file.tasks,
            resources: Some(file.resources), audit: vec![],
        }, SCHEMA_VERSION).map_err(|_|invalid())?;
        Ok(Self { alias, data })
    }
    pub fn alias(&self) -> &str { &self.alias }
    pub fn task_count(&self) -> usize { self.data.tasks.len() }
    pub fn resource_count(&self) -> usize { self.data.resources.len() }
}

impl LocalPlanner {
    /// Explicit local owner only. Takes one coherent snapshot without changing
    /// or creating a profile; excludes other owners/profiles, audit and auth.
    pub fn export_selected_plan(&self, owner_id:i64) -> Result<(String,Vec<u8>), ControlError> {
        if !(1..=MAX_OWNER_ID).contains(&owner_id) { return Err(invalid()); }
        let state=self.state.lock().map_err(|_|invalid())?;
        let empty=Profile::default();
        let (alias,p)=match state.owners.get(&owner_id) {
            Some(owner)=>(owner.selected.as_str(),owner.profiles.get(&owner.selected).ok_or_else(invalid)?),
            None=>("default",&empty),
        };
        let file=Transfer { format: FORMAT.into(), version:1, profile:alias.into(), next_id:p.next_id,
            tasks:p.tasks.iter().map(|t|DiskTask { id:t.id, category:t.category.name().into(), due:t.due,
                label:t.label.clone(), state:match t.state {TaskState::Open=>"open",TaskState::Done=>"done",TaskState::Cancelled=>"cancelled"}.into() }).collect(),
            resources:p.resources.iter().map(|(name,amount)|DiskResource {name:name.clone(),amount:*amount}).collect(),
        };
        let data=serde_json::to_vec_pretty(&file).map_err(|_|invalid())?;
        if data.len()>MAX_TRANSFER_BYTES { return Err(invalid()); }
        Ok((alias.into(),data))
    }

    /// Never replace or merge into an existing/linked alias. Explicit creation
    /// and selection happen under one lock, only in a local in-memory session.
    pub fn import_as_new_profile(&self, owner_id:i64, alias:&str, plan:&PortablePlan) -> Result<(),ControlError> {
        if !(1..=MAX_OWNER_ID).contains(&owner_id) || !valid_alias(alias) {
            return Err(error("Имя: 1–24 латинские буквы, цифры, дефис или подчёркивание."));
        }
        let mut state=self.state.lock().map_err(|_|invalid())?;
        if state.storage.is_some(){ return Err(error("Импорт доступен только в локальный план в памяти.")); }
        let owner=state.owners.get(&owner_id);
        if alias=="default" || owner.is_some_and(|o|o.profiles.contains_key(alias)) {
            return Err(error("Имя уже занято. Укажите новое имя: существующий профиль не перезаписывается."));
        }
        if owner.is_some_and(|o|o.profiles.len()>=MAX_PROFILES) || (owner.is_none() && state.owners.len()>=MAX_OWNERS) {
            return Err(error("Достигнут лимит профилей. Копия не импортирована."));
        }
        let owner=state.owners.entry(owner_id).or_insert_with(Owner::default);
        owner.profiles.insert(alias.into(),plan.data.clone());
        owner.selected=alias.into();
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn portable_round_trip_is_private_and_never_resets_a_profile() {
        let p=LocalPlanner::default();
        for (id,cmd) in [(7,"/profile first"),(7,"/task_add troops 5 March"),(7,"/task_done 1"),(7,"/resource_set grain 18"),
            (7,"/profile other"),(7,"/task_add shield 6 OtherSecret"),(8,"/task_add shield 7 OtherOwner"),(7,"/profile first")] {
            assert!(p.handle_at(id,cmd,100).is_some());
        }
        let (alias,bytes)=p.export_selected_plan(7).unwrap();assert_eq!(alias,"first");
        let text=std::str::from_utf8(&bytes).unwrap();
        for excluded in ["OtherSecret","OtherOwner","audit","owners","selected"] {assert!(!text.contains(excluded));}
        let draft=PortablePlan::read(&bytes).unwrap();assert_eq!((draft.task_count(),draft.resource_count()),(1,1));
        drop(p);
        let reopened=LocalPlanner::default();
        reopened.handle_at(7,"/resource_set grain 27",101);
        assert!(reopened.import_as_new_profile(7,"default",&draft).is_err());
        assert_eq!(reopened.handle_at(7,"/profile",102).unwrap(),"Активный профиль: default");
        reopened.import_as_new_profile(7,"first",&draft).unwrap();
        assert!(reopened.handle_at(7,"/report",102).unwrap().contains("выполнено вручную: 1"));
        assert!(reopened.handle_at(7,"/resources",102).unwrap().contains("grain: 18"));
        assert!(reopened.handle_at(7,"/task_add troops 5 Next",102).unwrap().contains("#2"));
        assert!(reopened.import_as_new_profile(7,"first",&draft).is_err());
        assert!(reopened.handle_profile_at(7,"default","/resources",103).unwrap().contains("grain: 27"));
        assert!(!reopened.has_profile(8,"first"));
    }
    #[test] fn invalid_or_duplicate_input_is_never_an_importable_draft() {
        let p=LocalPlanner::default();p.handle_at(1,"/resource_set grain 1",1);
        let (_,v)=p.export_selected_plan(1).unwrap();
        let value:serde_json::Value=serde_json::from_slice(&v).unwrap();
        for key in ["owners","audit","token","reminders"] {
            let mut bad=value.clone();bad[key]=true.into();assert!(PortablePlan::read(&serde_json::to_vec(&bad).unwrap()).is_err());
        }
        let mut bad=value.clone();bad["resources"].as_array_mut().unwrap().push(value["resources"][0].clone());
        assert!(PortablePlan::read(&serde_json::to_vec(&bad).unwrap()).is_err());
        assert!(PortablePlan::read(&vec![b' ';MAX_TRANSFER_BYTES+1]).is_err());
        assert!(PortablePlan::read(b"{").is_err());
        assert!(PortablePlan::read(text_replace(&v,"lap-auto/profile","other").as_bytes()).is_err());
    }
    fn text_replace(v:&[u8],from:&str,to:&str)->String{std::str::from_utf8(v).unwrap().replace(from,to)}
}
