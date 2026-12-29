use super::*;

fn run(r: &LocalReminders, owner: i64, text: &str, now: i64) -> String { r.handle_at(owner,text,now).unwrap() }

#[test]
fn explicit_opt_in_only_and_no_read_created_owner() {
    let r=LocalReminders::default();
    assert!(run(&r,1,"/reminders",100).contains("выключены"));
    assert!(run(&r,1,"/remind resources 5 Collect",100).contains("выключены"));
    assert!(r.owners.lock().unwrap().is_empty());
    assert!(run(&r,1,"/reminders_on extra",100).contains("выключены"));
    assert!(r.owners.lock().unwrap().is_empty());
    assert!(run(&r,1,"/reminders_on",100).contains("включены"));
    assert!(run(&r,1,"/reminders_on",100).contains("уже включены"));
    assert!(run(&r,1,"/remind resources 5 Collect",100).contains("#1"));
    assert!(run(&r,2,"/reminders",100).contains("выключены"));
}

#[test]
fn due_boundary_and_ack_are_deterministic_and_idempotent() {
    let r=LocalReminders::new(); run(&r,1,"/reminders_on",100);
    run(&r,1,"/reminder_add construction 1 Upgrade",100);
    assert!(run(&r,1,"/reminders",159).contains("через 1 мин"));
    assert!(run(&r,1,"/reminders_due",159).contains("нет"));
    assert!(run(&r,1,"/reminder_ack 1",159).contains("ещё не наступил"));
    let due=run(&r,1,"/reminders_due",160);
    assert!(due.contains("Upgrade") && due.contains("срок наступил"));
    assert_eq!(due,run(&r,1,"/reminders_due",160));
    assert!(run(&r,1,"/reminder_ack 1",160).contains("подтверждён вручную"));
    assert!(run(&r,1,"/reminder_ack 1",180).contains("UTC Unix 160"));
    assert!(run(&r,1,"/reminders_due",180).contains("нет"));
    assert_eq!(r.owners.lock().unwrap()[&1].records[0].outcome,Outcome::Acknowledged{at:160});
}

#[test]
fn owners_are_isolated_and_ids_belong_only_to_owner() {
    let r=LocalReminders::new();
    run(&r,11,"/reminders_on",100);run(&r,22,"/reminders_on",100);
    run(&r,11,"/remind research 1 OwnerAlpha",100);
    run(&r,22,"/remind troops 2 OwnerBeta",100);
    let a=run(&r,11,"/reminders",200);let b=run(&r,22,"/reminders",200);
    assert!(a.contains("OwnerAlpha") && !a.contains("OwnerBeta"));
    assert!(b.contains("OwnerBeta") && !b.contains("OwnerAlpha"));
    assert!(run(&r,22,"/reminder_ack 1",200).contains("ещё не наступил"));
    assert!(run(&r,11,"/reminder_ack 1",200).contains("подтверждён вручную"));
    assert_eq!(r.owners.lock().unwrap()[&22].records[0].outcome,Outcome::Open);
    assert!(run(&r,11,"/reminder_cancel 2",200).contains("не найдено"));
}

#[test]
fn opt_out_pauses_and_cancel_remains_available() {
    let r=LocalReminders::new();run(&r,1,"/reminders_on",0);
    run(&r,1,"/remind events 1 Event",0);run(&r,1,"/remind shield 2 Shield",0);
    run(&r,1,"/reminders_off",1);
    assert!(run(&r,1,"/reminders_due",300).contains("выключены"));
    assert!(!run(&r,1,"/reminders_due",300).contains("Event"));
    assert!(run(&r,1,"/remind rewards 1 Reject",300).contains("выключены"));
    assert!(run(&r,1,"/reminder_cancel 2",300).contains("отменено"));
    assert!(run(&r,1,"/reminder_cancel 2",301).contains("UTC Unix 300"));
    run(&r,1,"/reminders_on",310);
    let due=run(&r,1,"/reminders_due",310);assert!(due.contains("Event") && !due.contains("Shield") && !due.contains("Reject"));
    assert!(run(&r,1,"/reminder_ack 2",310).contains("не применено"));
}

#[test]
fn validation_rejects_bad_records_without_allocating_ids() {
    let r=LocalReminders::new();run(&r,1,"/reminders_on",10);
    for input in ["/remind fake 1 Task", "/remind heroes 0 Task", "/remind heroes -1 Task", "/remind heroes 43201 Task", "/remind heroes 1", "/remind heroes 1 Task\nfoo"] {
        let _=run(&r,1,input,10);
    }
    assert!(run(&r,1,&format!("/remind heroes 1 {}", "x".repeat(MAX_LABEL+1)),10).contains("180"));
    assert!(run(&r,1,"/remind heroes 1 overflow",MAX_TIME-30).contains("пределы"));
    assert!(run(&r,0,"/reminders_on",10).contains("Некорректная"));
    assert!(run(&r,1,"/reminders_on",MAX_TIME+1).contains("Некорректная"));
    assert!(r.handle_at(1,"/login secret",100).is_none());
    assert!(r.handle_at(1,"/unknown",100).is_none());
    assert!(r.owners.lock().unwrap()[&1].records.is_empty());
    assert!(run(&r,1,"/remind heroes 1 Valid",10).contains("#1"));
}

#[test]
fn archive_reclaims_terminal_only_and_id_never_reused() {
    let r=LocalReminders::new();run(&r,1,"/reminders_on",0);
    for i in 1..=MAX_RECORDS { assert!(run(&r,1,&format!("/remind alliance 1 Synthetic{i}"),0).contains(&format!("#{i}"))); }
    assert!(run(&r,1,"/remind events 1 Full",0).contains("Лимит"));
    run(&r,1,"/reminder_ack 1",60);run(&r,1,"/reminder_cancel 2",61);
    assert!(run(&r,1,"/reminder_archive",61).contains("2"));
    assert!(run(&r,1,"/remind events 1 New",61).contains("#101"));
    let owners=r.owners.lock().unwrap();let owner=&owners[&1];
    assert_eq!(owner.records.len(),99);assert!(owner.records.iter().all(Record::open));
    assert!(!owner.records.iter().any(|record|record.id==1 || record.id==2));
}

#[test]
fn list_order_uses_due_then_id_and_caps_output() {
    let r=LocalReminders::new();run(&r,1,"/reminders_on",0);
    run(&r,1,"/remind resources 3 Third",0);
    run(&r,1,"/remind reports 1 First",0);
    run(&r,1,"/remind equipment 1 Second",0);
    for i in 0..15 { run(&r,1,&format!("/remind caravans 5 More{i}"),0); }
    let due=run(&r,1,"/reminders_due",300);
    assert!(due.contains("Показано 12 из 18"));
    assert!(due.find("First").unwrap()<due.find("Second").unwrap());
    assert!(due.find("Second").unwrap()<due.find("Third").unwrap());
    assert_eq!(due.matches(" — срок наступил").count(),MAX_SHOWN);
}

#[test]
fn all_categories_and_extension_allowlist_are_explicit() {
    let r=LocalReminders::new();run(&r,1,"/reminders_on",0);
    for category in CATEGORIES { assert!(run(&r,1,&format!("/remind {category} 1 Manual check"),0).contains("сохранено")); }
    assert_eq!(r.owners.lock().unwrap()[&1].records.len(),CATEGORIES.len());
    assert!(r.accepts("/reminders_due"));assert!(!r.accepts("/reminders_due@somebot"));
    assert!(!r.accepts("/start") && !r.accepts("/type") && !r.accepts("/password"));
    assert!(r.help().unwrap().contains("фоновых сообщений"));
}
