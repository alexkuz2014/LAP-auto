use super::*;
use std::collections::VecDeque;
use std::sync::Mutex;

fn msg(id: i64, user: i64, chat: i64, kind: &str, when: i64, text: &str) -> Update {
    Update { update_id: id, message: Some(json!({"date": when, "chat": {"id": chat, "type": kind}, "from": {"id": user, "is_bot": false}, "text": text})) }
}

#[test]
fn exact_allowlist_and_token_validation() {
    assert_eq!(parse_allowlist("17,23 17").unwrap(), BTreeSet::from([17, 23]));
    for bad in ["", "0", "-12", "username", "12:34", "12,not-a-user"] { assert!(parse_allowlist(bad).is_err()); }
    validate_token("123456:fake-token").unwrap();
    let secret = "bad_token_with/slash";
    assert!(!validate_token(secret).unwrap_err().to_string().contains(secret));
    let c = BotConfig {token: "123456:private-token".into(), allowed_user_ids: BTreeSet::from([17])};
    assert!(!format!("{c:?}").contains(&c.token));
}

#[test]
fn only_direct_private_fresh_commands() {
    let allowed = BTreeSet::from([17]);
    let now = unix_now();
    assert_eq!(accepted(msg(1,17,17,"private",now,"/tap 12 34"), &allowed, now, now), Some((17, Command::Tap(12,34))));
    assert!(accepted(msg(1,17,17,"group",now,"/start"), &allowed, now, now).is_none());
    assert!(accepted(msg(1,18,18,"private",now,"/start"), &allowed, now, now).is_none());
    assert!(accepted(msg(1,17,18,"private",now,"/start"), &allowed, now, now).is_none());
    assert!(accepted(msg(1,17,17,"private",now-1,"/start"), &allowed, now, now).is_none());
    assert!(accepted(msg(1,17,17,"private",now-600,"/start"), &allowed, now-900, now).is_none());
    assert!(accepted(msg(1,17,17,"private",now,"OTP secret"), &allowed, now, now).is_none());
    let mut forwarded = msg(1,17,17,"private",now,"/start");
    forwarded.message.as_mut().unwrap()["forward_origin"] = json!({"type":"user"});
    assert!(accepted(forwarded, &allowed, now, now).is_none());
    let mut automated = msg(1,17,17,"private",now,"/start");
    automated.message.as_mut().unwrap()["from"]["is_bot"] = json!(true);
    assert!(accepted(automated, &allowed, now, now).is_none());
}

#[test]
fn strict_parser_and_no_arbitrary_actions() {
    assert_eq!(command("/swipe 1 2 3 4"), Some(Command::Swipe(1,2,3,4,350)));
    assert_eq!(command("/swipe 1 2 3 4 800"), Some(Command::Swipe(1,2,3,4,800)));
    assert_eq!(command("/menu"), Some(Command::Menu));
    assert_eq!(command("/home"), Some(Command::Key(ControlKey::Home)));
    assert_eq!(command("/back"), Some(Command::Key(ControlKey::Back)));
    for bad in ["/tap -1 2", "/tap 100000 2", "/tap 1 2 3", "/tap +1 2", "/swipe 1 2 3 4 0", "/login", "/type secret", "/key 123", "/start foo", "/shell whoami"] { assert!(command(bad).is_none(), "{bad}"); }
}

#[test]
fn rate_limit_is_sanitized_and_preserves_retry_time() {
    let secret = "123:fake-private-token";
    let err = TelegramFailure::from_response(429, Some(&json!({"ok":false,"error_code":429,"description":secret,"parameters":{"retry_after":13}})),None);
    assert_eq!(err.kind, FailureKind::RateLimit);
    assert_eq!(err.delay(Duration::from_secs(1)), Duration::from_secs(13));
    assert!(!format!("{err:?}").contains(secret));
    assert!(!err.into_control_error("getUpdates").to_string().contains(secret));
    assert_eq!(TelegramFailure::from_response(502,None,None).kind, FailureKind::Transient);
    assert_eq!(TelegramFailure::from_response(409,None,None).kind, FailureKind::Permanent);
}

#[derive(Default)]
struct FakeControl(Mutex<Vec<String>>);
impl FakeControl {
    fn record(&self, s: impl Into<String>) -> Result<(), ControlError> { self.0.lock().unwrap().push(s.into()); Ok(()) }
}
impl Control for FakeControl {
    fn status(&self) -> Result<String, ControlError> { self.record("status")?; Ok("ready".into()) }
    fn screenshot(&self) -> Result<Frame, ControlError> { self.record("screen")?; Ok(Frame { png: PNG_SIGNATURE.to_vec(), width: 100, height: 100 }) }
    fn tap(&self, x:u32, y:u32) -> Result<(),ControlError> { self.record(format!("tap {x} {y}")) }
    fn swipe(&self,x1:u32,y1:u32,x2:u32,y2:u32,ms:u32)->Result<(),ControlError>{self.record(format!("swipe {x1} {y1} {x2} {y2} {ms}"))}
    fn key(&self,key:ControlKey)->Result<(),ControlError>{self.record(format!("key {key:?}"))}
    fn start(&self)->Result<(),ControlError>{self.record("start")}
    fn stop(&self)->Result<(),ControlError>{self.record("stop")}
}

struct FakeTransport {
    batches: Mutex<VecDeque<Vec<Update>>>,
    polls: Mutex<Vec<(Option<i64>, u32)>>,
    replies: Mutex<Vec<(i64, String)>>,
    stop: Arc<AtomicBool>,
}
impl Transport for FakeTransport {
    fn updates(&self, offset: Option<i64>, timeout: u32) -> TransportResult<Vec<Update>> {
        self.polls.lock().unwrap().push((offset, timeout));
        if let Some(batch) = self.batches.lock().unwrap().pop_front() { Ok(batch) }
        else { self.stop.store(true, Ordering::Release); Ok(vec![]) }
    }
    fn message(&self, chat: i64, text: &str) -> TransportResult<()> { self.replies.lock().unwrap().push((chat,text.into())); Ok(()) }
    fn photo(&self, chat:i64, _frame:Frame, target:Option<&str>)->TransportResult<()>{ self.replies.lock().unwrap().push((chat,target.map_or_else(|| "PNG".into(),|id|format!("{id}:PNG")))); Ok(()) }
}

#[test]
fn runner_discards_backlog_and_duplicates_serially() {
    let now = unix_now() + 2;
    let stop = Arc::new(AtomicBool::new(false));
    let transport = FakeTransport {
        batches: Mutex::new(VecDeque::from([
            vec![msg(50,17,17,"private",now,"/start")],
            vec![msg(54,17,17,"private",now,"/screen"),msg(51,17,17,"private",now,"/tap 3 4"),msg(51,17,17,"private",now,"/tap 3 4"),msg(52,18,18,"private",now,"/stop"),msg(53,17,17,"group",now,"/start")],
        ])),
        polls: Mutex::new(vec![]), replies: Mutex::new(vec![]), stop: stop.clone(),
    };
    let control = FakeControl::default();
    run_loop(&transport, &BTreeSet::from([17]), &control, &stop, None).unwrap();
    assert_eq!(*transport.polls.lock().unwrap(), vec![(Some(-1),0),(Some(51),POLL_TIMEOUT),(Some(55),POLL_TIMEOUT)]);
    assert_eq!(*control.0.lock().unwrap(), vec!["tap 3 4", "screen"]);
    assert_eq!(*transport.replies.lock().unwrap(), vec![(17,"Готово".into()),(17,"PNG".into())]);
}

#[test]
fn status_is_limited_without_splitting_unicode() {
    let s = limited_status(&"😀".repeat(3_000));
    assert!(s.encode_utf16().count() <= 4_096);
    assert!(s.ends_with('…'));
    assert_eq!(limited_status(" "), "Состояние недоступно");
}

#[test]
fn extensions_only_receive_authorized_unreserved_slash_commands() {
    struct Extension(Mutex<Vec<(i64, String)>>);
    impl BotExtension for Extension {
        fn handle(&self, owner: i64, text: &str) -> Option<String> {
            self.0.lock().unwrap().push((owner, text.into()));
            (text == "/plan").then(|| "plan available".into())
        }
        fn help(&self) -> Option<&str> { Some("/plan — offline plan") }
    }
    let now = unix_now() + 2;
    let stop = Arc::new(AtomicBool::new(false));
    let transport = FakeTransport {
        batches: Mutex::new(VecDeque::from([vec![], vec![msg(1,18,18,"private",now,"/plan"), msg(2,17,17,"private",now,"/tap bad"), msg(3,17,17,"private",now,"/plan"), msg(4,17,17,"private",now,"hidden text"), msg(5,17,17,"private",now,"/menu"), msg(6,17,17,"private",now,"/unknown sensitive"), msg(7,17,17,"private",now,"/login secret")]])),
        polls: Mutex::new(vec![]), replies: Mutex::new(vec![]), stop: stop.clone(),
    };
    let control = FakeControl::default();
    let extension = Extension(Mutex::new(vec![]));
    run_loop(&transport, &BTreeSet::from([17]), &control, &stop, Some(&extension)).unwrap();
    assert_eq!(*extension.0.lock().unwrap(), vec![(17,"/plan".into())]);
    assert!(control.0.lock().unwrap().is_empty());
    let replies = transport.replies.lock().unwrap();
    assert_eq!(replies.len(), 5);
    assert_eq!(replies[1].1, "plan available");
    assert!(replies[2].1.contains("/plan — offline plan"));
}

#[test]
fn menu_exposes_only_installed_features() {
    assert!(!menu_rows(None).iter().flatten().any(|x| *x == "/plan"));
    struct Planner;
    impl BotExtension for Planner {
        fn handle(&self, _: i64, _: &str) -> Option<String> { None }
    }
    let rows = menu_rows(Some(&Planner));
    for required in ["/status", "/screen", "/start", "/stop", "/back", "/home", "/plan", "/profiles", "/profile", "/tasks", "/report", "/audit", "/calc", "/help", "/menu"] {
        assert!(rows.iter().flatten().any(|x| *x == required), "missing {required}");
    }
    assert!(!rows.iter().flatten().any(|x| *x == "/tap" || *x == "/task_add"));
    assert!(help_text(Some(&Planner)).contains("Управление устройством"));
    let calculators = calculator_help(Some(&Planner));
    assert!(calculators.contains("/calc_time") && calculators.contains("/calc_resources") && calculators.contains("/calc_train"));
    assert_eq!(calculator_help(None), "Калькуляторы не подключены.");
}

#[test]
fn menu_reminders_shown_only_for_installed_module() {
    struct Reminders;
    impl BotExtension for Reminders {
        fn handle(&self, _: i64, _: &str) -> Option<String> { None }
        fn accepts(&self, name: &str) -> bool { matches!(name, "/reminders" | "/reminders_due" | "/reminders_on" | "/reminders_off" | "/reminder_add") }
    }
    let rows = menu_rows(Some(&Reminders));
    for name in ["/reminders", "/reminders_due", "/reminders_on", "/reminders_off"] {
        assert!(rows.iter().flatten().any(|entry| *entry == name));
        assert!(!menu_rows(None).iter().flatten().any(|entry| *entry == name));
    }
    assert!(!rows.iter().flatten().any(|entry| *entry == "/reminder_add"));
}

#[test]
fn menu_linked_profile_buttons_require_module_and_no_parameters() {
    struct Link;
    impl BotExtension for Link {
        fn handle(&self, _: i64, _: &str) -> Option<String> { None }
        fn accepts(&self,name:&str)->bool { matches!(name, "/linked" | "/linked_tasks" | "/linked_today" | "/linked_resources" | "/linked_report" | "/linked_audit" | "/linked_task_add") }
    }
    let rows = menu_rows(Some(&Link));
    for name in ["/linked", "/linked_tasks", "/linked_resources", "/linked_today", "/linked_report", "/linked_audit"] {
        assert!(rows.iter().flatten().any(|entry| *entry == name));
        assert!(!menu_rows(None).iter().flatten().any(|entry| *entry == name));
    }
    assert!(!rows.iter().flatten().any(|entry| *entry == "/linked_task_add"));
}

#[test]
fn discovery_drains_backlog_and_only_accepts_exact_direct_private_message() {
    let code = "abcdef0123456789abcdef0123456789";
    let exact = format!("/id {code}");
    let now = unix_now() + 2;
    let stop = Arc::new(AtomicBool::new(false));
    let mut forwarded = msg(6,66,66,"private",now,&exact);
    forwarded.message.as_mut().unwrap()["forward_origin"] = json!({"type":"user"});
    let transport = FakeTransport {
        batches: Mutex::new(VecDeque::from([
            vec![msg(1,11,11,"private",now,&exact)],
            vec![msg(2,22,22,"group",now,&exact), msg(3,33,34,"private",now,&exact),
                 msg(4,44,44,"private",now-600,&exact), msg(5,55,55,"private",now,"/id wrong"), forwarded,
                 msg(7,77,77,"private",now,&format!("{exact} ")), msg(8,88,88,"private",now,&exact)],
        ])),
        polls: Mutex::new(vec![]), replies: Mutex::new(vec![]), stop: stop.clone(),
    };
    let mut ready = false;
    let result = discover_with(&transport, &stop, |challenge| {
        assert_eq!(challenge, code);
        assert_eq!(*transport.polls.lock().unwrap(), vec![(Some(-1),0)]);
        ready = true;
    }, || Ok(code.into())).unwrap();
    assert!(ready);
    assert_eq!(result, Some(88));
    assert!(transport.replies.lock().unwrap().is_empty());
}

#[test]
fn discovery_cancels_without_issuing_challenge() {
    let stop = Arc::new(AtomicBool::new(true));
    let transport = FakeTransport { batches: Mutex::new(VecDeque::new()), polls: Mutex::new(vec![]), replies: Mutex::new(vec![]), stop: stop.clone() };
    let result = discover_with(&transport, &stop, |_| panic!("should not display"), || panic!("should not generate")).unwrap();
    assert_eq!(result, None);
    assert!(transport.polls.lock().unwrap().is_empty());
}

#[test]
fn random_challenges_are_hex_and_distinct() {
    let first = random_challenge().unwrap();
    let second = random_challenge().unwrap();
    assert_eq!(first.len(), 32);
    assert!(first.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_ne!(first, second);
}

#[test]
fn scoped_poller_preserves_identity_ignores_backlog_and_never_uses_extensions() {
    use scoped::perform_scoped;
    #[derive(Default)]
    struct Routes(Mutex<Vec<(i64,String)>>);
    impl ScopedDeviceControl for Routes {
        fn begin_polling(&self,_:&BTreeSet<i64>)->Result<(),ControlError>{Ok(())}
        fn end_polling(&self)->Result<(),ControlError>{Ok(())}

        fn devices(&self,user:i64)->Vec<String>{ vec![format!("device-{user}")] }
        fn select(&self, user:i64,target:Option<&str>)->Result<(),ControlError> {
            self.0.lock().unwrap().push((user,format!("select:{}",target.unwrap_or(""))));
            target.map(|_|()).ok_or_else(||ControlError::new("hidden local diagnostic"))
        }
        fn dispatch(&self,user:i64,action:DeviceAction,deliver:&mut dyn FnMut(DeviceResponse))->Result<(),ControlError>{
            self.0.lock().unwrap().push((user,format!("{action:?}")));
            match action {
                DeviceAction::Screen=> deliver(DeviceResponse::Photo{target: format!("device-{user}"), frame:Frame{png:PNG_SIGNATURE.into(),width:1,height:1}}),
                DeviceAction::Status=>return Err(ControlError::new("hidden local diagnostic")),
                _=>deliver(DeviceResponse::Done{target: format!("device-{user}")}),
            }
            Ok(())
        }
    }
    let now=unix_now()+2;let stop=Arc::new(AtomicBool::new(false));
    let m=|seq,user,body|msg(seq,user,user,"private",now,body);
    let transport=FakeTransport{batches:Mutex::new(VecDeque::from([
        vec![m(1,17,"/start")],
        vec![m(2,17,"/devices"),m(3,17,"/select device-17"),m(4,18,"/select device-18"),
             m(5,18,"/screen"),m(5,18,"/screen"),m(6,17,"/status"),m(7,17,"/plan"),m(8,19,"/stop"),
             m(9,17,"/select device-17 wrong"),msg(10,17,17,"group",now,"/start"),m(11,17,"/login private-code")],
    ])),polls:Mutex::new(vec![]),replies:Mutex::new(vec![]),stop:stop.clone()};
    let devices=Routes::default();
    poll(&transport,&BTreeSet::from([17,18]),&stop,|user,cmd|perform_scoped(&transport,&devices,&stop,user,cmd)).unwrap();
    assert_eq!(*devices.0.lock().unwrap(),[(17,"select:device-17".into()),(18,"select:device-18".into()),(18,"Screen".into()),(17,"Status".into()),(17,"select:".into())]);
    let replies=transport.replies.lock().unwrap();
    assert!(replies.iter().any(|(user,text)|*user==17 && text.contains("device-17") && !text.contains("device-18")));
    assert_eq!(replies.iter().filter(|(_,r)|r=="device-18:PNG").map(|(u,_)|*u).collect::<Vec<_>>(),[18]);
    assert!(replies.iter().all(|(user,text)|*user!=19 && !text.contains("hidden local diagnostic") && !text.contains("private-code")));
}

#[test]
fn leased_extension_displays_only_once_during_lease_and_remains_optional() {
    struct Leased(Arc<AtomicBool>);
    impl BotExtension for Leased {
        fn accepts(&self,name:&str)->bool{name=="/inspectgame"}
        fn handle(&self,_:i64,_:&str)->Option<String>{panic!("must not drop delivery lease")}
        fn with_reply(&self,owner:i64,cmd:&str,send:&mut dyn FnMut(&str))->bool{
            assert_eq!(owner,23);
            if cmd=="/inspectgame ru"{return true;} // revoked: no reply
            self.0.store(true,Ordering::SeqCst);send("fixed-status");send("do not send");self.0.store(false,Ordering::SeqCst);true
        }
    }
    struct Sink(Arc<AtomicBool>,Mutex<Vec<String>>);
    impl Transport for Sink {
        fn updates(&self,_:Option<i64>,_:u32)->TransportResult<Vec<Update>>{unreachable!()}
        fn message(&self,chat:i64,text:&str)->TransportResult<()>{
            assert_eq!(chat,23);assert!(self.0.load(Ordering::SeqCst));self.1.lock().unwrap().push(text.to_owned());Ok(())
        }
        fn photo(&self,_:i64,_:Frame,_:Option<&str>)->TransportResult<()>{panic!("no image")}
    }
    let hold=Arc::new(AtomicBool::new(false));
    let hub=crate::ExtensionHub::new(vec![Arc::new(Leased(hold.clone()))]);
    let tx=Sink(hold,Mutex::new(vec![]));
    assert!(menu_rows(Some(&hub)).iter().flatten().any(|b|*b=="/inspectgame"));
    assert!(!menu_rows(None).iter().flatten().any(|b|*b=="/inspectgame"));
    for c in ["/inspectgame","/inspectgame ru"] {
        perform(&tx,&FakeControl::default(),23,Command::Extension(c.into()),Some(&hub)).unwrap();
    }
    assert_eq!(*tx.1.lock().unwrap(),["fixed-status"]);
}
