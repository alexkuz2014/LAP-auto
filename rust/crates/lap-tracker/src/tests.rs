use super::*;
use serde_json::json;
use std::collections::VecDeque;

const FAKE_KEY: &str = "lap_test_only_not_real";

#[derive(Default)]
struct FakeTransport {
    requests: Mutex<Vec<Endpoint>>,
    responses: Mutex<VecDeque<Result<Response, TrackerError>>>,
}
impl Transport for FakeTransport {
    fn get(&self, endpoint: &Endpoint) -> Result<Response, TrackerError> {
        self.requests.lock().unwrap().push(endpoint.clone());
        self.responses.lock().unwrap().pop_front().expect("unexpected fake request")
    }
}
fn response(status: u16, body: Value) -> Response {
    Response { status, body: serde_json::to_vec(&body).unwrap(), cache_state: None, header_quota: None, retry_after: None }
}
fn fake_client(responses: Vec<Response>) -> (TrackerClient, Arc<FakeTransport>) {
    let transport = Arc::new(FakeTransport { responses: Mutex::new(responses.into_iter().map(Ok).collect()), ..FakeTransport::default() });
    (TrackerClient { transport: transport.clone(), rate: Mutex::new(RateState::default()), secret: FAKE_KEY.into() }, transport)
}

#[test]
fn exact_safe_urls_without_query_or_key() {
    let p = Endpoint::Player(145563254785).url().unwrap();
    assert_eq!(p.as_str(), "https://api.lastasylumtracker.com/v1/players/145563254785");
    let a = Endpoint::Alliance {server: 1, tag: validated_tag("[NML]").unwrap()}.url().unwrap();
    assert_eq!(a.as_str(), "https://api.lastasylumtracker.com/v1/alliances/1/NML");
    let international = Endpoint::Alliance {server: 1, tag: validated_tag("АБ1").unwrap()}.url().unwrap();
    assert_eq!(international.host_str(), Some("api.lastasylumtracker.com"));
    assert!(international.path().contains("%D0"));
    assert!(international.query().is_none());
    for tag in ["", "..", "x/y", "x?fresh=1", "https://evil.invalid", "x%2Fmap", "x\r\nAuthorization", "[NML", "A B"] {
        assert_eq!(validated_tag(tag), Err(TrackerError::InvalidTag));
    }
}

#[test]
fn offline_key_validation_and_disabled_extension_do_not_echo_secret() {
    validate_api_key(FAKE_KEY).unwrap();
    for bad in ["invalid", "lap_", "lap_a\r\n", "lap_/path", "lap_ä"] {
        assert_eq!(validate_api_key(bad), Err(TrackerError::InvalidKey));
        assert!(!validate_api_key(bad).unwrap_err().to_string().contains(bad));
    }
    let disabled = TrackerExtension::disabled();
    assert!(!disabled.is_enabled());
    assert!(disabled.handle(1, "/tracker_player 17").unwrap().contains("выключен"));
    assert!(disabled.handle(1, "/tracker_alliance 1 NML").unwrap().contains("выключен"));
    assert!(disabled.handle(1, "/tracker").unwrap().contains("выключен"));
    assert!(disabled.handle(1, "/tracker_set_key secret").is_none());
    assert!(disabled.handle(0, "/tracker").is_none());
    assert!(!disabled.handle(1, &format!("/tracker {FAKE_KEY}")).unwrap().contains(FAKE_KEY));
}

#[test]
fn player_preserves_zero_and_unknown_age_and_omits_coordinates() {
    let body = json!({"ok":true,"player":{"uid":"17","nick":format!("Test{FAKE_KEY}"),"power":0,"kills":null,"lv":12,"kid":1,"x":999,"y":998},"cached":true,"age_seconds":null,"refreshing":false,"quota":{"limit":1000,"remaining":998}});
    let mut reply = response(200,body); reply.cache_state=Some(CacheState::Hit);
    let (client, fake) = fake_client(vec![reply]);
    let snapshot = client.player(17).unwrap();
    assert_eq!(snapshot.data.power,Some(0)); assert_eq!(snapshot.data.kills,None);
    assert_eq!(snapshot.freshness.age_seconds,None); assert_eq!(snapshot.freshness.cache_state,Some(CacheState::Hit));
    assert!(!format!("{snapshot:?}").contains(FAKE_KEY));
    let text=player_text(snapshot);
    assert!(text.contains("Мощь: 0") && text.contains("Убийства: неизвестно") && text.contains("возраст: неизвестно"));
    assert!(!text.contains(FAKE_KEY) && !text.contains("999"));
    assert_eq!(*fake.requests.lock().unwrap(),vec![Endpoint::Player(17)]);
}

#[test]
fn invalid_or_wrong_player_is_rejected_without_fabrication() {
    for body in [json!({"ok":true,"player":{"uid":18,"power":1}}), json!({"ok":true,"player":{"power":1}}),json!({"ok":false,"error":FAKE_KEY})] {
        let (client, _) = fake_client(vec![response(200,body)]);
        let error = client.player(17).unwrap_err();
        assert_eq!(error,TrackerError::InvalidResponse);
        assert!(!format!("{error:?} {error}").contains(FAKE_KEY));
    }
}

#[test]
fn alliance_reports_aggregate_known_rows_not_member_identity_or_offline() {
    let body = json!({"ok":true,"alliance":{"name":"Example","abbreviation":"NML","server":1,"level":9,"member_count":90},"members":[{"uid":123,"name":"PrivateMemberName","power":100,"active":0,"online":null}, {"uid":124,"name":"OtherMemberName","power":null,"active":12,"joined_at":null}, {"active":null}],"cached":true,"age_seconds":4000,"refreshing":true});
    let (client, fake)=fake_client(vec![response(200,body)]);
    let snapshot=client.alliance(1,"NML").unwrap();
    let stats=snapshot.data.statistics.as_ref().unwrap();
    assert_eq!(stats.returned_rows,3); assert_eq!(stats.known_power_rows,1); assert_eq!(stats.sum_known_power,100);
    assert_eq!(stats.known_activity_rows,2); assert_eq!(stats.sum_known_activity,12);
    assert_eq!(snapshot.data.member_count,Some(90));
    let text=alliance_text(snapshot,1,"NML");
    assert!(text.contains("4000 с") && text.contains("обновляет копию в фоне") && text.contains("не означает, что игрок офлайн"));
    assert!(!text.contains("PrivateMemberName") && !text.contains("OtherMemberName"));
    assert_eq!(*fake.requests.lock().unwrap(),vec![Endpoint::Alliance{server:1,tag:"NML".into()}]);
}

#[test]
fn alliance_wrong_tag_and_absent_roster_are_not_assumed() {
    let (client, _) = fake_client(vec![response(200,json!({"alliance":{"abbreviation":"OTHER","server":1}}))]);
    assert_eq!(client.alliance(1,"NML"),Err(TrackerError::InvalidResponse));
    let (client, _) = fake_client(vec![response(200,json!({"name":"Example","tag":"NML","kid":1,"lv":0,"members":null}))]);
    let s=client.alliance(1,"nml").unwrap();
    assert_eq!(s.data.level,Some(0)); assert!(s.data.statistics.is_none()); assert!(s.data.member_count.is_none());
    assert!(alliance_text(s,1,"nml").contains("агрегаты неизвестны"));
}

#[test]
fn rate_limit_respects_interval_day_and_provider_exhaustion() {
    let t=Instant::now(); let mut state=RateState::default();
    state.reserve(t,11).unwrap();
    assert_eq!(state.reserve(t + Duration::from_secs(1),11),Err(TrackerError::LocalRateLimit{retry_after:1}));
    state.reserve(t + MIN_INTERVAL,11).unwrap();
    state.used=LOCAL_DAILY_LIMIT;
    assert_eq!(state.reserve(t + Duration::from_secs(10),11),Err(TrackerError::LocalDailyLimit));
    state.reserve(t + Duration::from_secs(12),12).unwrap();
    assert_eq!(state.used,1);
    state.observe(t + Duration::from_secs(12),429,Some(&Quota{remaining:Some(0),..Quota::default()}),None);
    assert_eq!(state.reserve(t + Duration::from_secs(15),12),Err(TrackerError::RemoteRateLimit{retry_after:None,exhausted:true}));
    state.reserve(t + Duration::from_secs(20),13).unwrap();
    state.observe(t + Duration::from_secs(20),429,None,Some(60));
    assert_eq!(state.reserve(t + Duration::from_secs(21),13),Err(TrackerError::LocalRateLimit{retry_after:59}));
}

#[test]
fn provider_error_messages_are_sanitized_and_429_blocks_further_calls() {
    let (client, fake)=fake_client(vec![response(429,json!({"ok":false,"error":FAKE_KEY,"quota":{"remaining":0}}))]);
    assert_eq!(client.player(17),Err(TrackerError::RemoteRateLimit{retry_after:None,exhausted:true}));
    assert_eq!(client.player(18),Err(TrackerError::RemoteRateLimit{retry_after:None,exhausted:true}));
    assert_eq!(fake.requests.lock().unwrap().len(),1);
    for status in [401,403,404,409,502,503,504] {
        let (client, _) = fake_client(vec![response(status,json!({"description":FAKE_KEY}))]);
        let err=client.player(17).unwrap_err();
        assert_eq!(err,TrackerError::Http(status)); assert!(!format!("{err:?} {err}").contains(FAKE_KEY));
    }
}

#[test]
fn quota_headers_and_body_merge_conservatively() {
    let mut reply=response(200,json!({"ok":true,"uid":17,"quota":{"used":4,"remaining":100}}));
    reply.header_quota=Some(Quota{limit:Some(1000),used:None,remaining:Some(0)});
    let (client, fake)=fake_client(vec![reply]);
    let snapshot=client.player(17).unwrap();
    assert_eq!(snapshot.quota.unwrap(),Quota{limit:Some(1000),used:Some(4),remaining:Some(0)});
    assert_eq!(client.player(18),Err(TrackerError::RemoteRateLimit{retry_after:None,exhausted:true}));
    assert_eq!(fake.requests.lock().unwrap().len(),1);
}

#[test]
fn extension_only_sends_explicit_valid_read_requests() {
    let (client,fake)=fake_client(vec![response(200,json!({"uid":17,"power":12}))]);
    let extension=TrackerExtension{client:Some(client)};
    assert!(extension.handle(17,"/tracker").unwrap().contains("включён"));
    assert!(extension.handle(17,"/tracker_player 0").unwrap().contains("положительным"));
    assert!(extension.handle(17,"/tracker_alliance 1 ../../map").unwrap().contains("Тег:"));
    assert!(extension.handle(17,&format!("/tracker_alliance 1 {FAKE_KEY}")).unwrap().contains("Команда не выполнена"));
    assert!(extension.handle(17,"/tracker_map 1").is_none());
    assert!(fake.requests.lock().unwrap().is_empty());
    assert!(extension.handle(17,"/tracker_player 17").unwrap().contains("Мощь: 12"));
    assert_eq!(*fake.requests.lock().unwrap(),vec![Endpoint::Player(17)]);
    assert!(extension.handle(17,"/tracker_player 18").unwrap().contains("интервал"));
    assert_eq!(fake.requests.lock().unwrap().len(),1);
}
