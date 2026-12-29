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
    fn photo(&self, chat:i64, _frame:Frame)->TransportResult<()>{ self.replies.lock().unwrap().push((chat,"PNG".into())); Ok(()) }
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
    assert_eq!(*transport.replies.lock().unwrap(), vec![(17,"Done".into()),(17,"PNG".into())]);
}

#[test]
fn status_is_limited_without_splitting_unicode() {
    let s = limited_status(&"😀".repeat(3_000));
    assert!(s.encode_utf16().count() <= 4_096);
    assert!(s.ends_with('…'));
    assert_eq!(limited_status(" "), "No status available");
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
