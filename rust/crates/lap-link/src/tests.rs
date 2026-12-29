use super::*;

fn setup()->(Arc<LocalPlanner>,LocalProfileLink){
    let planner=Arc::new(LocalPlanner::default());
    planner.handle_at(1,"/profile alpha",10);planner.handle_at(1,"/task_add research 1 AlphaOnly",10);
    planner.handle_at(1,"/profile beta",10);planner.handle_at(1,"/task_add construction 1 BetaOnly",10);
    let link=LocalProfileLink::new(planner.clone(),1,BTreeSet::from([11,22])).unwrap();(planner,link)
}
fn call(link:&LocalProfileLink,id:i64,cmd:&str)->String{link.handle_at(id,cmd,20).unwrap()}

#[test] fn unlinked_and_unknown_owner_never_access_profile(){
    let(planner,link)=setup();assert!(link.linked_profile().unwrap().is_none());
    assert_eq!(call(&link,11,"/linked_tasks"),NOT_LINKED);
    assert!(link.link_profile(33,"alpha").is_err());assert!(link.link_profile(11,"missing").is_err());
    assert!(link.linked_profile().unwrap().is_none());
    assert!(planner.handle_at(1,"/profile",20).unwrap().contains("beta"));
}
#[test] fn exactly_one_profile_and_owner_with_no_selection_change(){
    let(planner,link)=setup();link.link_profile(11,"alpha").unwrap();link.link_profile(11,"alpha").unwrap();
    assert!(link.link_profile(22,"alpha").is_err());assert!(link.link_profile(11,"beta").is_err());
    let owner=call(&link,11,"/linked_tasks");assert!(owner.contains("AlphaOnly")&&!owner.contains("BetaOnly"));
    let other=call(&link,22,"/linked_tasks");assert_eq!(other,NOT_LINKED);assert!(!other.contains("alpha"));
    assert!(call(&link,11,"/linked_resource_set grain 123").contains("123"));
    assert!(call(&link,11,"/linked_task_add troops 3 NewAlpha").contains("#2"));
    assert!(planner.handle_at(1,"/profile",20).unwrap().contains("beta"));
    assert!(!planner.handle_at(1,"/tasks",20).unwrap().contains("NewAlpha"));
    assert!(!planner.handle_at(1,"/resources",20).unwrap().contains("123"));
    planner.handle_at(1,"/profile alpha",21);
    assert!(planner.handle_at(1,"/tasks",21).unwrap().contains("NewAlpha"));
    assert!(planner.handle_at(1,"/resources",21).unwrap().contains("grain: 123"));
}
#[test] fn unknown_or_privilege_switching_commands_never_forward(){
    let(planner,link)=setup();link.link_profile(11,"alpha").unwrap();
    for input in ["/profile beta","/profiles","/linked_profile beta","/linked_profiles","/tracker","/reminders","/login secret","/linked_shell whoami"]{assert!(link.handle_at(11,input,20).is_none());}
    assert_eq!(call(&link,22,"/linked_task_add troops 1 Reject"),NOT_LINKED);
    assert!(!call(&link,11,"/linked_tasks").contains("Reject"));
    assert!(planner.handle_at(1,"/profile",20).unwrap().contains("beta"));
}
#[test] fn unlink_and_allowlist_change_require_new_explicit_link(){
    let(_,link)=setup();link.link_profile(11,"alpha").unwrap();assert!(link.unlink().unwrap());assert!(!link.unlink().unwrap());
    assert_eq!(call(&link,11,"/linked_tasks"),NOT_LINKED);
    link.link_profile(22,"beta").unwrap();assert!(call(&link,22,"/linked_tasks").contains("BetaOnly"));
    link.replace_allowlist(BTreeSet::from([11])).unwrap();assert_eq!(call(&link,22,"/linked_tasks"),NOT_LINKED);
    link.replace_allowlist(BTreeSet::from([11,22])).unwrap();assert_eq!(call(&link,22,"/linked_tasks"),NOT_LINKED);
    link.link_profile(22,"beta").unwrap();link.replace_allowlist(BTreeSet::from([11,22])).unwrap();assert!(call(&link,22,"/linked_tasks").contains("BetaOnly"));
    // Adding even a different allowed owner revokes the old mapping.
    link.replace_allowlist(BTreeSet::from([11,22,33])).unwrap();assert_eq!(call(&link,22,"/linked_tasks"),NOT_LINKED);
}
#[test] fn session_close_is_permanent_and_new_session_starts_unlinked(){
    let(planner,link)=setup();link.link_profile(11,"alpha").unwrap();link.close_session().unwrap();
    assert!(link.link_profile(11,"alpha").is_err());assert!(link.replace_allowlist(BTreeSet::from([11])).is_err());
    assert_eq!(call(&link,11,"/linked_tasks"),NOT_LINKED);
    let next=LocalProfileLink::new(planner,1,BTreeSet::from([11])).unwrap();assert_eq!(call(&next,11,"/linked_tasks"),NOT_LINKED);
}
#[test] fn implicit_default_exists_but_missing_named_alias_does_not_create(){
    let planner=Arc::new(LocalPlanner::default());let link=LocalProfileLink::new(planner.clone(),1,BTreeSet::from([11])).unwrap();
    assert!(link.link_profile(11,"invented").is_err());assert!(!planner.has_profile(1,"invented"));
    link.link_profile(11,"default").unwrap();assert!(call(&link,11,"/linked_tasks").contains("нет"));
    assert!(call(&link,11,"/linked_task_add resources 2 Shared").contains("#1"));
    assert!(planner.handle_at(1,"/tasks",21).unwrap().contains("Shared"));
}
