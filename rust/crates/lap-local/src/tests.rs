use super::*;

fn planner(s:&LocalSaas,a:PlannerAction,now:i64)->String{s.execute_at(LocalAction::Planner(a),now).unwrap()}
fn reminders(s:&LocalSaas,a:ReminderAction,now:i64)->String{s.execute_at(LocalAction::Reminders(a),now).unwrap()}
fn tracker(s:&LocalSaas,a:TrackerAction)->String{s.execute_at(LocalAction::Tracker(a),1).unwrap()}

#[test]
fn constructs_without_telegram_and_tracker_default_is_disabled() {
    assert!(LocalSaas::new(0).is_err());assert!(LocalSaas::new(MAX_OWNER_ID+1).is_err());
    let session=LocalSaas::new(1).unwrap();assert_eq!(session.owner_id(),1);assert!(!session.is_persistent());assert!(!session.tracker_enabled());
    assert!(tracker(&session,TrackerAction::Status).contains("выключен"));
    assert!(tracker(&session,TrackerAction::Player{uid:17}).contains("выключен"));
    assert!(tracker(&session,TrackerAction::Alliance{server:1,tag:"NML".into()}).contains("выключен"));
    let secret="invalid_example_secret";let error=session.set_tracker_key(Some(secret)).unwrap_err();assert!(!error.to_string().contains(secret));assert!(!session.tracker_enabled());
    // Building the opt-in provider client and its local status do not contact it.
    session.set_tracker_key(Some("lap_fake_key_for_offline_test")).unwrap();assert!(session.tracker_enabled());
    assert!(tracker(&session,TrackerAction::Status).contains("включён"));
    assert!(session.set_tracker_key(Some(secret)).is_err());assert!(session.tracker_enabled());
    session.set_tracker_key(None).unwrap();assert!(!session.tracker_enabled());
}

#[test]
fn all_planner_groups_route_to_same_local_session() {
    let s=LocalSaas::new(1).unwrap();assert!(planner(&s,PlannerAction::Help,1).contains("только память"));
    assert!(planner(&s,PlannerAction::Profiles,1).contains("default"));
    assert!(planner(&s,PlannerAction::SelectProfile{alias:"alpha".into()},1).contains("alpha"));
    assert!(planner(&s,PlannerAction::CurrentProfile,1).contains("alpha"));
    assert!(planner(&s,PlannerAction::AddTask{category:Category::Construction,minutes:1,label:"Build".into()},100).contains("#1"));
    assert!(planner(&s,PlannerAction::AddTask{category:Category::Heroes,minutes:2880,label:"Hero".into()},100).contains("#2"));
    assert!(planner(&s,PlannerAction::Tasks,100).contains("Build"));
    assert!(!planner(&s,PlannerAction::Today,100).contains("Hero"));
    assert!(!planner(&s,PlannerAction::Category{category:Category::Construction},100).contains("Hero"));
    assert!(planner(&s,PlannerAction::ResourceSet{name:"grain".into(),amount:100},100).contains("100"));
    assert!(planner(&s,PlannerAction::ResourceAdjust{name:"grain".into(),delta:-20},101).contains("80"));
    assert!(planner(&s,PlannerAction::Resources,101).contains("grain: 80"));
    assert!(planner(&s,PlannerAction::TaskDone{id:1},102).contains("выполненной"));
    assert!(planner(&s,PlannerAction::TaskCancel{id:2},103).contains("отменена"));
    assert!(planner(&s,PlannerAction::Report,104).contains("выполнено вручную: 1"));
    assert!(planner(&s,PlannerAction::Audit,104).contains("task_done"));
    assert!(planner(&s,PlannerAction::ArchiveTasks,104).contains("2"));
    assert!(planner(&s,PlannerAction::CalcTime{minutes:60,bonus_percent:100},1).contains("0 ч 30 мин"));
    assert!(planner(&s,PlannerAction::CalcResources{target:200,stock:50,rate:100},1).contains("1 ч 30 мин"));
    assert!(planner(&s,PlannerAction::CalcTrain{count:100,seconds:30,queues:2},1).contains("0 ч 25 мин"));
}

#[test]
fn local_instances_are_isolated_even_with_same_numeric_id() {
    let a=LocalSaas::new(1).unwrap();let b=LocalSaas::new(1).unwrap();
    planner(&a,PlannerAction::AddTask{category:Category::Research,minutes:1,label:"PrivateA".into()},100);
    assert!(planner(&a,PlannerAction::Tasks,100).contains("PrivateA"));
    assert!(!planner(&b,PlannerAction::Tasks,100).contains("PrivateA"));
    assert!(reminders(&a,ReminderAction::Enable,100).contains("включены"));
    assert!(reminders(&b,ReminderAction::List,100).contains("выключены"));
}

#[test]
fn reminder_opt_in_due_and_ack_are_local_and_separate_from_tasks() {
    let s=LocalSaas::new(1).unwrap();
    let add=ReminderAction::Add{category:Category::Shield,minutes:1,label:"Check manually".into()};
    assert!(reminders(&s,add.clone(),100).contains("выключены"));
    reminders(&s,ReminderAction::Enable,100);assert!(reminders(&s,add,100).contains("#1"));
    planner(&s,PlannerAction::AddTask{category:Category::Shield,minutes:1,label:"Separate task".into()},100);
    assert!(reminders(&s,ReminderAction::List,159).contains("через 1 мин"));
    assert!(reminders(&s,ReminderAction::Due,160).contains("Check manually"));
    assert!(reminders(&s,ReminderAction::Acknowledge{id:1},159).contains("ещё не наступил"));
    assert!(reminders(&s,ReminderAction::Acknowledge{id:1},160).contains("подтверждён вручную"));
    assert!(planner(&s,PlannerAction::Tasks,160).contains("Separate task"));
    assert!(reminders(&s,ReminderAction::Archive,161).contains("1"));
    reminders(&s,ReminderAction::Add{category:Category::Events,minutes:1,label:"Cancel".into()},162);
    assert!(reminders(&s,ReminderAction::Cancel{id:2},163).contains("отменено"));
    assert!(reminders(&s,ReminderAction::Disable,164).contains("приостановлены"));
}

#[test]
fn typed_arguments_reject_injection_invalid_bounds_and_missing_values() {
    let s=LocalSaas::new(1).unwrap();
    for action in [PlannerAction::SelectProfile{alias:"alpha /profile other".into()},PlannerAction::AddTask{category:Category::Resources,minutes:0,label:"x".into()},PlannerAction::AddTask{category:Category::Resources,minutes:1,label:"x\n/task_archive".into()},PlannerAction::ResourceSet{name:"bad name".into(),amount:100},PlannerAction::ResourceAdjust{name:"grain".into(),delta:i64::MIN},PlannerAction::TaskDone{id:0},PlannerAction::CalcTrain{count:1,seconds:1,queues:0}] {
        assert!(s.execute_at(LocalAction::Planner(action),100).is_err());
    }
    assert!(s.execute_at(LocalAction::Tracker(TrackerAction::Alliance{server:1,tag:"../../map".into()}),100).is_err());
    assert!(s.execute_at(LocalAction::Tracker(TrackerAction::Player{uid:0}),100).is_err());
    assert!(s.execute_at(LocalAction::Reminders(ReminderAction::Add{category:Category::Heroes,minutes:1,label:"\rfoo".into()}),100).is_err());
    assert!(s.execute_at(LocalAction::Planner(PlannerAction::Tasks),MAX_TIME+1).is_err());
    assert!(planner(&s,PlannerAction::Tasks,100).contains("нет"));
    assert!(planner(&s,PlannerAction::CurrentProfile,100).contains("default"));
}
