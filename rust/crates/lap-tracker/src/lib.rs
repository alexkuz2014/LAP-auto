//! Opt-in, read-only fan tracker client. No game login, device control, refresh,
//! map scanning, mutations, scraping, or automatic/background requests.
use lap_core::BotExtension;
use reqwest::blocking::Client;
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION};
use reqwest::redirect::Policy;
use reqwest::Url;
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use std::fmt;
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const API: &str = "https://api.lastasylumtracker.com";
const MAX_RESPONSE: u64 = 4 * 1024 * 1024;
const MIN_INTERVAL: Duration = Duration::from_secs(2);
const LOCAL_DAILY_LIMIT: u32 = 300;
const HELP: &str = "Трекер (сторонний источник, только чтение):\n/tracker — состояние подключения и справка\n/tracker_player <uid> — профиль игрока\n/tracker_alliance <сервер> <тег> — сводка альянса\nДанные могут быть устаревшими или отсутствовать. Запрос совершается только по явной команде; не отправляйте API-ключ в Telegram.";
const DISABLED: &str = "Трекер выключен. Для включения укажите личный API-ключ в локальной настройке. Не присылайте его в Telegram. Игровой аккаунт не нужен.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrackerError {
    InvalidKey,
    InvalidUid,
    InvalidServer,
    InvalidTag,
    LocalRateLimit { retry_after: u64 },
    LocalDailyLimit,
    RemoteRateLimit { retry_after: Option<u64>, exhausted: bool },
    Http(u16),
    Transport,
    InvalidResponse,
    Unavailable,
}

impl fmt::Display for TrackerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidKey => f.write_str("Некорректный формат API-ключа трекера"),
            Self::InvalidUid => f.write_str("UID должен быть положительным целым числом"),
            Self::InvalidServer => f.write_str("Номер сервера должен быть положительным целым числом"),
            Self::InvalidTag => f.write_str("Тег: 1–32 буквы, цифры, дефис или подчёркивание; регистр сохраняется"),
            Self::LocalRateLimit { retry_after } => write!(f, "Локальный интервал запросов: подождите {retry_after} с"),
            Self::LocalDailyLimit => write!(f, "Локальный лимит {LOCAL_DAILY_LIMIT} запросов за день UTC исчерпан"),
            Self::RemoteRateLimit { exhausted: true, .. } => f.write_str("Дневная квота трекера исчерпана; сброс в 00:00 UTC"),
            Self::RemoteRateLimit { retry_after: Some(secs), .. } => write!(f, "Трекер ограничил запросы: повторите через {secs} с"),
            Self::RemoteRateLimit { .. } => f.write_str("Трекер ограничил запросы; повторите позже"),
            Self::Http(401) => f.write_str("Трекер отклонил API-ключ. Проверьте локальную настройку"),
            Self::Http(403) => f.write_str("Трекер не разрешил запрос; проверьте доступ у поставщика"),
            Self::Http(404) => f.write_str("Профиль или альянс не найден в трекере"),
            Self::Http(409) => f.write_str("Неоднозначный результат. Уточните точный UID или регистр тега и сервер"),
            Self::Http(502 | 503 | 504) => f.write_str("Трекер сейчас не смог подготовить данные. Повторите вручную позже"),
            Self::Http(status) => write!(f, "Трекер отклонил запрос (HTTP {status})"),
            Self::Transport => f.write_str("Не удалось связаться с трекером; автоматического повтора нет"),
            Self::InvalidResponse => f.write_str("Трекер вернул неизвестный формат или не подтвердил запрошенный профиль"),
            Self::Unavailable => f.write_str("Локальный клиент трекера недоступен"),
        }
    }
}
impl std::error::Error for TrackerError {}

fn digits<T: std::str::FromStr>(input: &str) -> Option<T> {
    if input.is_empty() || input.len() > 20 || !input.bytes().all(|b| b.is_ascii_digit()) { return None; }
    input.parse().ok()
}

fn validated_tag(input: &str) -> Result<String, TrackerError> {
    let tag = input.strip_prefix('[').and_then(|s| s.strip_suffix(']')).unwrap_or(input);
    if tag.is_empty() || tag.chars().count() > 32 || tag.len() > 128
        || !tag.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-')
    { return Err(TrackerError::InvalidTag); }
    Ok(tag.to_owned())
}

fn optional_u64<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where D: Deserializer<'de> {
    let value = Value::deserialize(deserializer)?;
    Ok(match value {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => digits(&s),
        _ => None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheState { Hit, Stale, Miss, Live, Stored }
impl CacheState {
    fn parse(value: &str) -> Option<Self> {
        Some(match value { "hit" => Self::Hit, "stale" => Self::Stale, "miss" => Self::Miss,
            "live" => Self::Live, "stored" => Self::Stored, _ => return None })
    }
    fn name(self) -> &'static str { match self { Self::Hit => "hit", Self::Stale => "stale", Self::Miss => "miss", Self::Live => "live", Self::Stored => "stored" } }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Freshness {
    pub cached: Option<bool>,
    #[serde(deserialize_with = "optional_u64")]
    pub age_seconds: Option<u64>,
    #[serde(deserialize_with = "optional_u64")]
    pub cache_seconds: Option<u64>,
    pub refreshing: Option<bool>,
    pub pro_required: Option<bool>,
    #[serde(skip)]
    pub cache_state: Option<CacheState>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Quota {
    #[serde(deserialize_with = "optional_u64")]
    pub limit: Option<u64>,
    #[serde(deserialize_with = "optional_u64")]
    pub used: Option<u64>,
    #[serde(deserialize_with = "optional_u64")]
    pub remaining: Option<u64>,
}

/// Deliberately retain only non-sensitive profile statistics, not coordinates,
/// personal attributes, troop contents, or alliance member identities.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct PlayerProfile {
    #[serde(deserialize_with = "optional_u64")]
    pub uid: Option<u64>,
    pub nick: Option<String>,
    #[serde(deserialize_with = "optional_u64")]
    pub power: Option<u64>,
    #[serde(deserialize_with = "optional_u64")]
    pub kills: Option<u64>,
    #[serde(deserialize_with = "optional_u64")]
    pub lv: Option<u64>,
    #[serde(deserialize_with = "optional_u64")]
    pub kid: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
struct MemberStatistic {
    #[serde(deserialize_with = "optional_u64")]
    power: Option<u64>,
    #[serde(deserialize_with = "optional_u64")]
    active: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
struct RawAlliance {
    name: Option<String>,
    tag: Option<String>,
    abbreviation: Option<String>,
    abbr: Option<String>,
    #[serde(deserialize_with = "optional_u64")]
    server: Option<u64>,
    #[serde(deserialize_with = "optional_u64")]
    kid: Option<u64>,
    #[serde(deserialize_with = "optional_u64")]
    level: Option<u64>,
    #[serde(deserialize_with = "optional_u64")]
    lv: Option<u64>,
    #[serde(deserialize_with = "optional_u64")]
    member_count: Option<u64>,
    #[serde(deserialize_with = "optional_u64")]
    members_count: Option<u64>,
    members: Option<Vec<MemberStatistic>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AllianceStatistics {
    pub returned_rows: usize,
    pub known_power_rows: usize,
    pub sum_known_power: u128,
    pub known_activity_rows: usize,
    pub sum_known_activity: u128,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AllianceProfile {
    pub name: Option<String>,
    pub tag: Option<String>,
    pub server: Option<u64>,
    pub level: Option<u64>,
    pub member_count: Option<u64>,
    pub statistics: Option<AllianceStatistics>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot<T> {
    pub data: T,
    pub freshness: Freshness,
    pub quota: Option<Quota>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Endpoint { Player(u64), Alliance { server: u32, tag: String } }
impl Endpoint {
    fn url(&self) -> Result<Url, TrackerError> {
        let mut url = Url::parse(API).map_err(|_| TrackerError::Unavailable)?;
        {
            let mut path = url.path_segments_mut().map_err(|_| TrackerError::Unavailable)?;
            path.clear().push("v1");
            match self {
                Self::Player(uid) => { path.push("players").push(&uid.to_string()); }
                Self::Alliance {server, tag} => { path.push("alliances").push(&server.to_string()).push(tag); }
            }
        }
        Ok(url)
    }
}

struct Response {
    status: u16,
    body: Vec<u8>,
    cache_state: Option<CacheState>,
    header_quota: Option<Quota>,
    retry_after: Option<u64>,
}
trait Transport: Send + Sync {
    fn get(&self, endpoint: &Endpoint) -> Result<Response, TrackerError>;
}
struct HttpsTransport { client: Client, authorization: HeaderValue }

fn numeric_header(headers: &HeaderMap, name: &'static str) -> Option<u64> {
    headers.get(name).and_then(|h| h.to_str().ok()).and_then(digits)
}

/// Offline format check only; it does not verify account access or key validity remotely.
pub fn validate_api_key(key: &str) -> Result<(), TrackerError> {
    let suffix = key.strip_prefix("lap_").ok_or(TrackerError::InvalidKey)?;
    if suffix.is_empty() || key.len() > 256 || !suffix.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        return Err(TrackerError::InvalidKey);
    }
    Ok(())
}
impl HttpsTransport {
    fn new(key: &str) -> Result<Self, TrackerError> {
        validate_api_key(key)?;
        let mut authorization = HeaderValue::from_str(&format!("Bearer {key}")).map_err(|_| TrackerError::InvalidKey)?;
        authorization.set_sensitive(true);
        let client = Client::builder().https_only(true).redirect(Policy::none()).no_proxy()
            .user_agent("LAP-auto/0.1 (read-only tracker client)")
            .connect_timeout(Duration::from_secs(5)).timeout(Duration::from_secs(12))
            .build().map_err(|_| TrackerError::Unavailable)?;
        Ok(Self { client, authorization })
    }
}
impl Transport for HttpsTransport {
    fn get(&self, endpoint: &Endpoint) -> Result<Response, TrackerError> {
        // Never attach any request's debug output or raw reqwest error to result.
        let response = self.client.get(endpoint.url()?).header(AUTHORIZATION, self.authorization.clone())
            .send().map_err(|_| TrackerError::Transport)?;
        let status = response.status().as_u16();
        let headers = response.headers();
        let cache_state = headers.get("X-Cache").and_then(|h| h.to_str().ok()).and_then(CacheState::parse);
        let limit = numeric_header(headers, "x-ratelimit-limit");
        let remaining = numeric_header(headers, "x-ratelimit-remaining");
        let header_quota = (limit.is_some() || remaining.is_some()).then_some(Quota { limit, remaining, used: None });
        let retry_after = numeric_header(headers, "retry-after");
        let mut body = Vec::new();
        if response.take(MAX_RESPONSE + 1).read_to_end(&mut body).is_err() { return Err(TrackerError::Transport); }
        if body.len() as u64 > MAX_RESPONSE { return Err(TrackerError::InvalidResponse); }
        Ok(Response { status, body, cache_state, header_quota, retry_after })
    }
}

#[derive(Default)]
struct RateState {
    day: Option<u64>,
    used: u32,
    last: Option<Instant>,
    provider_exhausted: bool,
    cooldown: Option<Instant>,
}
fn utc_day() -> Result<u64, TrackerError> {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() / 86_400).map_err(|_| TrackerError::Unavailable)
}
fn ceil_seconds(duration: Duration) -> u64 { duration.as_secs().saturating_add(u64::from(duration.subsec_nanos() > 0)) }
impl RateState {
    fn reserve(&mut self, now: Instant, day: u64) -> Result<(), TrackerError> {
        if self.day.is_none_or(|previous| day > previous) {
            self.day = Some(day); self.used = 0; self.provider_exhausted = false;
        }
        if self.provider_exhausted { return Err(TrackerError::RemoteRateLimit { retry_after: None, exhausted: true }); }
        if self.used >= LOCAL_DAILY_LIMIT { return Err(TrackerError::LocalDailyLimit); }
        if let Some(until) = self.cooldown {
            if until > now { return Err(TrackerError::LocalRateLimit { retry_after: ceil_seconds(until.duration_since(now)) }); }
        }
        if let Some(last) = self.last {
            if let Some(remaining) = MIN_INTERVAL.checked_sub(now.saturating_duration_since(last)) {
                if !remaining.is_zero() { return Err(TrackerError::LocalRateLimit { retry_after: ceil_seconds(remaining) }); }
            }
        }
        self.last = Some(now);
        self.used += 1; // Even failed requests may consume the provider's quota.
        Ok(())
    }
    fn observe(&mut self, now: Instant, status: u16, quota: Option<&Quota>, retry_after: Option<u64>) {
        if quota.and_then(|q| q.remaining) == Some(0) { self.provider_exhausted = true; }
        if status == 429 && !self.provider_exhausted {
            let seconds = retry_after.unwrap_or(60).max(1);
            self.cooldown = now.checked_add(Duration::from_secs(seconds));
            // Never ignore an unrepresentably large back-off.
            if self.cooldown.is_none() { self.provider_exhausted = true; }
        }
    }
}

fn merge_quota(mut body: Option<Quota>, header: Option<&Quota>) -> Option<Quota> {
    if let Some(header) = header {
        let q = body.get_or_insert_with(Quota::default);
        if q.limit.is_none() { q.limit = header.limit; }
        q.remaining = match (q.remaining, header.remaining) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
    }
    body
}
fn metadata(root: &Value, response: &Response) -> Result<(Freshness, Option<Quota>), TrackerError> {
    let mut freshness: Freshness = serde_json::from_value(root.clone()).map_err(|_| TrackerError::InvalidResponse)?;
    freshness.cache_state = response.cache_state;
    let body_quota: Option<Quota> = root.get("quota").filter(|v| !v.is_null()).map(|v| serde_json::from_value(v.clone())).transpose().map_err(|_| TrackerError::InvalidResponse)?;
    Ok((freshness, merge_quota(body_quota, response.header_quota.as_ref())))
}

/// One client key and one local rate budget, shared by all explicitly authorized
/// owners using this process. No cached personal or roster records are retained.
pub struct TrackerClient { transport: Arc<dyn Transport>, rate: Mutex<RateState>, secret: String }
impl fmt::Debug for TrackerClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("TrackerClient(key=<redacted>)") }
}
impl TrackerClient {
    pub fn new(api_key: impl AsRef<str>) -> Result<Self, TrackerError> {
        let key = api_key.as_ref();
        Ok(Self { transport: Arc::new(HttpsTransport::new(key)?), rate: Mutex::new(RateState::default()), secret: key.to_owned() })
    }

    fn fetch(&self, endpoint: Endpoint) -> Result<(Value, Freshness, Option<Quota>), TrackerError> {
        self.rate.lock().map_err(|_| TrackerError::Unavailable)?.reserve(Instant::now(), utc_day()?)?;
        let response = self.transport.get(&endpoint)?;
        let parsed = serde_json::from_slice::<Value>(&response.body).ok();
        // Inspect only numeric quota on errors; descriptions may echo credentials.
        let fallback_quota = parsed.as_ref().and_then(|v| v.get("quota")).and_then(|v| serde_json::from_value::<Quota>(v.clone()).ok());
        let quota = merge_quota(fallback_quota, response.header_quota.as_ref());
        self.rate.lock().map_err(|_| TrackerError::Unavailable)?.observe(Instant::now(), response.status, quota.as_ref(), response.retry_after);
        if response.status == 429 {
            return Err(TrackerError::RemoteRateLimit { retry_after: response.retry_after, exhausted: quota.as_ref().and_then(|q| q.remaining) == Some(0) });
        }
        if !(200..300).contains(&response.status) { return Err(TrackerError::Http(response.status)); }
        let root = parsed.ok_or(TrackerError::InvalidResponse)?;
        if !root.is_object() || root.get("ok").is_some_and(|value| value.as_bool() != Some(true)) { return Err(TrackerError::InvalidResponse); }
        let (freshness, quota) = metadata(&root, &response)?;
        // Merged header/body fields can reveal exhaustion even if body lacked remaining.
        self.rate.lock().map_err(|_| TrackerError::Unavailable)?.observe(Instant::now(), response.status, quota.as_ref(), response.retry_after);
        Ok((root, freshness, quota))
    }

    pub fn player(&self, uid: u64) -> Result<Snapshot<PlayerProfile>, TrackerError> {
        if uid == 0 { return Err(TrackerError::InvalidUid); }
        let (root, freshness, quota) = self.fetch(Endpoint::Player(uid))?;
        // Accommodate direct profile fields and a named envelope; verify identity
        // either way because provider docs describe fields, not every JSON shape.
        let mut profile = [root.get("player"), root.get("profile"), root.get("data"), Some(&root)].into_iter().flatten()
            .filter_map(|value| serde_json::from_value::<PlayerProfile>(value.clone()).ok())
            .find(|player| player.uid == Some(uid)).ok_or(TrackerError::InvalidResponse)?;
        profile.nick = self.redact_label(profile.nick);
        Ok(Snapshot { data: profile, freshness, quota })
    }

    pub fn alliance(&self, server: u32, tag: &str) -> Result<Snapshot<AllianceProfile>, TrackerError> {
        if server == 0 { return Err(TrackerError::InvalidServer); }
        let tag = validated_tag(tag)?;
        if tag.contains(self.secret.as_str()) { return Err(TrackerError::InvalidTag); }
        let (root, freshness, quota) = self.fetch(Endpoint::Alliance { server, tag: tag.clone() })?;
        let mut raw = [root.get("alliance"), root.get("data"), Some(&root)].into_iter().flatten()
            .filter_map(|value| serde_json::from_value::<RawAlliance>(value.clone()).ok())
            .find(|profile| profile.tag.is_some() || profile.abbreviation.is_some() || profile.abbr.is_some()).ok_or(TrackerError::InvalidResponse)?;
        let same_tag = |found: &str| validated_tag(found).is_ok_and(|value| value.eq_ignore_ascii_case(&tag) || value.to_lowercase() == tag.to_lowercase());
        if [raw.server, raw.kid].into_iter().flatten().any(|kid| kid != u64::from(server))
            || [raw.tag.as_deref(), raw.abbreviation.as_deref(), raw.abbr.as_deref()].into_iter().flatten().any(|found| !same_tag(found)) {
            return Err(TrackerError::InvalidResponse);
        }
        if raw.members.is_none() {
            raw.members = root.get("members").filter(|v| !v.is_null()).map(|v| serde_json::from_value(v.clone())).transpose().map_err(|_| TrackerError::InvalidResponse)?;
        }
        let statistics = raw.members.map(|members| {
            let mut result = AllianceStatistics { returned_rows: members.len(), ..AllianceStatistics::default() };
            for member in members {
                if let Some(power) = member.power { result.known_power_rows += 1; result.sum_known_power += u128::from(power); }
                if let Some(active) = member.active { result.known_activity_rows += 1; result.sum_known_activity += u128::from(active); }
            }
            result
        });
        let data = AllianceProfile { name: self.redact_label(raw.name), tag: self.redact_label(raw.tag.or(raw.abbreviation).or(raw.abbr)), server: raw.server.or(raw.kid), level: raw.level.or(raw.lv), member_count: raw.member_count.or(raw.members_count), statistics };
        Ok(Snapshot { data, freshness, quota })
    }
    fn redact_label(&self, label: Option<String>) -> Option<String> {
        label.map(|value| value.replace(self.secret.as_str(), "[скрыто]").chars().filter(|c| !c.is_control()).take(100).collect())
    }
}

fn unknown(value: Option<u64>) -> String { value.map_or_else(|| "неизвестно".into(), |v| v.to_string()) }
fn safe_label(value: Option<&str>) -> String {
    let Some(value) = value else { return "неизвестно".into(); };
    let result: String = value.chars().filter(|c| !c.is_control()).take(100).collect();
    if result.trim().is_empty() { "неизвестно".into() } else { result }
}
fn source_note(freshness: &Freshness, quota: Option<&Quota>) -> String {
    let mut lines = vec!["Источник: Last Asylum Tracker (сторонний, не официальный источник игры).".to_owned()];
    let cache = match freshness.cached { Some(true) => "сохранённая копия", Some(false) => "не из сохранённой копии по API", None => "тип копии неизвестен" };
    lines.push(format!("Данные: {cache}; возраст: {}", freshness.age_seconds.map_or_else(|| "неизвестно".into(), |age| format!("{age} с"))));
    if let Some(state) = freshness.cache_state { lines.push(format!("Метка кэша: {}", state.name())); }
    if freshness.refreshing == Some(true) { lines.push("Поставщик сообщает, что обновляет копию в фоне. Не считаем её уже обновлённой.".into()); }
    if freshness.pro_required == Some(true) { lines.push("Поставщик ограничивает актуализацию этим ключом; живые данные не подтверждены.".into()); }
    if let Some(quota) = quota { lines.push(format!("Квота поставщика: осталось {} из {} (день UTC).", unknown(quota.remaining), unknown(quota.limit))); }
    lines.join("\n")
}

fn player_text(snapshot: Snapshot<PlayerProfile>) -> String {
    let p = snapshot.data;
    format!("Игрок: {}\nUID: {}\nСервер: {}\nУровень святилища: {}\nМощь: {}\nУбийства: {}\n\n{}", safe_label(p.nick.as_deref()), unknown(p.uid), unknown(p.kid), unknown(p.lv), unknown(p.power), unknown(p.kills), source_note(&snapshot.freshness, snapshot.quota.as_ref()))
}
fn alliance_text(snapshot: Snapshot<AllianceProfile>, requested_server: u32, requested_tag: &str) -> String {
    let a = snapshot.data;
    let mut result = format!("Альянс: {}\nТег по источнику: {}\nСервер по источнику: {}\nЗапрошено: {} / {}\nУровень: {}\nЧисло участников по источнику: {}", safe_label(a.name.as_deref()), safe_label(a.tag.as_deref()), unknown(a.server), requested_server, requested_tag, unknown(a.level), unknown(a.member_count));
    if let Some(stats) = a.statistics {
        result.push_str(&format!("\nСтрок в полученном составе: {}\nМощь: известна для {} строк; сумма известных значений: {}\nАктивность за неделю: известна для {} строк; сумма известных значений: {}", stats.returned_rows, stats.known_power_rows, if stats.known_power_rows > 0 { stats.sum_known_power.to_string() } else { "неизвестно".into() }, stats.known_activity_rows, if stats.known_activity_rows > 0 { stats.sum_known_activity.to_string() } else { "неизвестно".into() }));
    } else { result.push_str("\nСостав в ответе отсутствует; агрегаты неизвестны."); }
    result.push_str("\nОнлайн и дата вступления скрыты источником; отсутствие данных не означает, что игрок офлайн.");
    result.push_str("\n\n"); result.push_str(&source_note(&snapshot.freshness, snapshot.quota.as_ref()));
    result
}

/// Optional BotExtension; must be installed inside the private, allowlisted core
/// dispatcher. Construct locally; never provide the API key as a bot command.
#[derive(Default)]
pub struct TrackerExtension { client: Option<TrackerClient> }
impl fmt::Debug for TrackerExtension {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.debug_struct("TrackerExtension").field("enabled", &self.is_enabled()).finish() }
}
impl TrackerExtension {
    pub fn new(api_key: impl AsRef<str>) -> Result<Self, TrackerError> { Ok(Self { client: Some(TrackerClient::new(api_key)?) }) }
    pub fn disabled() -> Self { Self::default() }
    pub fn is_enabled(&self) -> bool { self.client.is_some() }
}
impl BotExtension for TrackerExtension {
    fn accepts(&self, command_name: &str) -> bool { matches!(command_name, "/tracker" | "/tracker_player" | "/tracker_alliance") }
    fn help(&self) -> Option<&str> { Some(HELP) }
    fn handle(&self, owner_id: i64, command: &str) -> Option<String> {
        let head = command.split_whitespace().next()?;
        if !self.accepts(head) || owner_id <= 0 { return None; }
        if command.len() > 256 || command.chars().any(|c| c.is_control()) { return Some("Некорректная команда трекера.".into()); }
        let args: Vec<_> = command.split_whitespace().collect();
        if head == "/tracker" {
            if args.len() != 1 { return Some("Используйте /tracker без токенов и параметров.".into()); }
            return Some(if self.is_enabled() { format!("Трекер включён. Лимит клиента: {LOCAL_DAILY_LIMIT} запросов/день UTC, один запрос каждые 2 с. Это не гарантия остатка квоты поставщика.\n\n{HELP}") } else { format!("{DISABLED}\n\n{HELP}") });
        }
        let Some(client) = &self.client else { return Some(DISABLED.into()); };
        if command.contains(client.secret.as_str()) { return Some("API-ключ вводится только в локальной настройке. Команда не выполнена.".into()); }
        let reply = match args.as_slice() {
            ["/tracker_player", raw_uid] => match digits::<u64>(raw_uid).filter(|id| *id > 0) {
                Some(uid) => client.player(uid).map(player_text), None => Err(TrackerError::InvalidUid),
            },
            ["/tracker_alliance", raw_server, raw_tag] => match digits::<u32>(raw_server).filter(|id| *id > 0) {
                Some(server) => validated_tag(raw_tag).and_then(|tag| client.alliance(server, &tag).map(|snapshot| alliance_text(snapshot, server, &tag))),
                None => Err(TrackerError::InvalidServer),
            },
            _ => return Some(HELP.into()),
        };
        Some(reply.unwrap_or_else(|error| error.to_string()))
    }
}

#[cfg(test)]
mod tests;
