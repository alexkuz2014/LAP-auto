use crate::{Control, ControlError, ControlKey, Frame, TelegramReceiverIssue};
use reqwest::blocking::{multipart, Client, RequestBuilder, Response};
use reqwest::redirect::Policy;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fmt;
use std::io::Read;
use std::sync::{atomic::{AtomicBool, Ordering}, Arc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

mod scoped;
pub use scoped::{run_scoped_bot, DeviceAction, DeviceResponse, ScopedDeviceControl};
#[cfg(feature="scoped-fixture")]
pub use scoped::run_scoped_fixture;

const API: &str = "https://api.telegram.org";
const MAX_RESPONSE: u64 = 4 * 1024 * 1024;
const MAX_PHOTO: usize = 10 * 1024 * 1024;
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(40);
const POLL_TIMEOUT: u32 = 25;
const MAX_COMMAND_AGE_SECS: i64 = 120;
const MAX_COORDINATE: u32 = 16_384;
const DISCOVERY_WINDOW: Duration = Duration::from_secs(120);
const PLANNER_ONLY: &str = "Режим планировщика: Android не подключён. Команды устройства и снимки экрана отключены.";
const PLANNER_HELP: &str = "Режим планировщика без Android.\n/menu — клавиатура планировщика\n/status — режим работы\n/help — список команд\nТолько личный чат разрешённого пользователя. Игровые действия недоступны; не присылайте логины, пароли и коды.";
const HELP: &str = "Управление устройством (вручную):\n/menu — открыть клавиатуру команд\n/status — состояние\n/screen — снимок экрана с размерами\n/tap X Y — касание, например /tap 120 300\n/swipe X1 Y1 X2 Y2 [МС] — свайп, например /swipe 50 400 50 100 350\n/back — назад\n/home — домой\n/start — запустить среду\n/stop — остановить среду\n/help — список команд\nРаботает только в личном чате разрешённого пользователя. Вход в аккаунт выполняется локально: не присылайте логины, пароли и коды в бот.";

/// Explicit configuration. No implicit user registration or discovered chat IDs.
#[derive(Clone)]
pub struct BotConfig {
    pub token: String,
    pub allowed_user_ids: BTreeSet<i64>,
}

/// Optional offline command extension, reached only after private sender and
/// message age checks. Return pre-sanitized owner-facing text, or None for unknown
/// commands. It must not handle authentication secrets or arbitrary replies.
pub trait BotExtension: Send + Sync {
    fn handle(&self, owner_id: i64, command: &str) -> Option<String>;

    /// Optional synchronous delivery. Screen-derived replies must remain inside
    /// the device's privacy lease up to the transport call. Returning true
    /// without delivering means "recognized, revoked": never fall back or retry.
    fn with_reply(&self, owner_id:i64, command:&str, deliver:&mut dyn FnMut(&str)) -> bool {
        if let Some(text)=self.handle(owner_id, command) { deliver(&text); true } else { false }
    }

    /// Existing planner command names. Override explicitly to introduce other
    /// command names; unknown messages are not delivered to extensions.
    fn accepts(&self, command_name: &str) -> bool {
        matches!(command_name, "/plan" | "/profile" | "/profiles" | "/task_add" | "/tasks" | "/task_done" | "/task_cancel" | "/report" | "/audit" | "/calc_time" | "/calc_resources" | "/calc_train")
    }

    fn help(&self) -> Option<&str> { None }
}

impl fmt::Debug for BotConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BotConfig")
            .field("token", &"<redacted>")
            .field("allowed_user_count", &self.allowed_user_ids.len())
            .finish()
    }
}

/// Reject invalid tokens without ever including the supplied value in errors.
pub fn validate_token(token: &str) -> Result<(), ControlError> {
    let (id, secret) = token.split_once(':').ok_or_else(|| ControlError::new("Invalid Telegram bot token format"))?;
    if token.len() > 256 || id.is_empty() || secret.is_empty()
        || !id.bytes().all(|b| b.is_ascii_digit())
        || !secret.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(ControlError::new("Invalid Telegram bot token format"));
    }
    Ok(())
}

/// Parse a nonempty comma/ASCII-whitespace-separated list of positive Telegram
/// user IDs. Duplicates are harmless; names and chat IDs are not accepted.
pub fn parse_allowlist(raw: &str) -> Result<BTreeSet<i64>, ControlError> {
    let mut ids = BTreeSet::new();
    for item in raw.split(|c: char| c == ',' || c.is_ascii_whitespace()).filter(|s| !s.is_empty()) {
        if !item.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ControlError::new("Telegram allowlist must contain positive numeric user IDs"));
        }
        let id = item.parse::<i64>().map_err(|_| ControlError::new("Invalid Telegram user ID"))?;
        if id <= 0 {
            return Err(ControlError::new("Telegram allowlist must contain positive numeric user IDs"));
        }
        ids.insert(id);
    }
    if ids.is_empty() {
        return Err(ControlError::new("Telegram user allowlist cannot be empty"));
    }
    Ok(ids)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailureKind {
    Transient,
    Permanent,
    RateLimit,
}

/// Never store remote descriptions, raw responses, reqwest errors or request URLs.
#[derive(Debug)]
struct TelegramFailure {
    kind: FailureKind,
    http_status: Option<u16>,
    api_code: Option<i64>,
    retry_after: Option<u64>,
}

impl TelegramFailure {
    fn transient() -> Self {
        Self { kind: FailureKind::Transient, http_status: None, api_code: None, retry_after: None }
    }

    fn from_response(status: u16, body: Option<&Value>, retry_header: Option<u64>) -> Self {
        let api_code = body.and_then(|v| v.get("error_code")).and_then(Value::as_i64);
        let retry_after = body.and_then(|v| v.get("parameters"))
            .and_then(|v| v.get("retry_after")).and_then(Value::as_u64).or(retry_header);
        let code = api_code.unwrap_or(i64::from(status));
        let kind = if code == 429 || status == 429 {
            FailureKind::RateLimit
        } else if (400..500).contains(&code) || (300..400).contains(&code) || (300..500).contains(&status) {
            FailureKind::Permanent
        } else {
            FailureKind::Transient
        };
        Self { kind, http_status: Some(status), api_code, retry_after }
    }

    fn delay(&self, backoff: Duration) -> Duration {
        if self.kind == FailureKind::RateLimit {
            Duration::from_secs(self.retry_after.unwrap_or(5).max(1))
        } else {
            backoff
        }
    }

    fn into_receiver_error(self) -> ControlError {
        let mut detail = String::from("Telegram getUpdates failed");
        if let Some(code) = self.http_status {
            detail.push_str(&format!(" (HTTP {code})"));
        }
        if let Some(code) = self.api_code {
            detail.push_str(&format!(" (API {code})"));
        }
        let code_is = |code: u16| self.http_status == Some(code) || self.api_code == Some(i64::from(code));
        let issue = if code_is(409) {
            detail.push_str("; verify no webhook or competing polling process is active");
            TelegramReceiverIssue::Conflict
        } else if code_is(401) {
            TelegramReceiverIssue::Unauthorized
        } else {
            match self.kind {
                FailureKind::Transient => TelegramReceiverIssue::Transport,
                FailureKind::RateLimit => TelegramReceiverIssue::RateLimited,
                FailureKind::Permanent => TelegramReceiverIssue::Other,
            }
        };
        ControlError::receiver(detail, issue)
    }
}

type TransportResult<T> = Result<T, TelegramFailure>;

#[derive(Deserialize)]
struct Update {
    update_id: i64,
    #[serde(default)]
    message: Option<Value>,
}

#[derive(Deserialize)]
struct User {
    id: i64,
    is_bot: bool,
}

#[derive(Deserialize)]
struct Chat {
    id: i64,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct Message {
    date: i64,
    chat: Chat,
    from: Option<User>,
    text: Option<String>,
    // Forwarded and externally sent content is not a direct manual command.
    #[serde(default)]
    forward_origin: Option<Value>,
    #[serde(default)]
    forward_date: Option<i64>,
    #[serde(default)]
    is_automatic_forward: bool,
    #[serde(default)]
    via_bot: Option<Value>,
    #[serde(default)]
    sender_chat: Option<Value>,
}

trait Transport {
    fn updates(&self, offset: Option<i64>, timeout: u32) -> TransportResult<Vec<Update>>;
    fn message(&self, chat: i64, text: &str) -> TransportResult<()>;
    fn photo(&self, chat: i64, frame: Frame, target: Option<&str>) -> TransportResult<()>;
    fn menu(&self, chat: i64, text: &str, _rows: &[Vec<&str>]) -> TransportResult<()> { self.message(chat, text) }
}

struct TelegramApi {
    token: String,
    client: Client,
}

impl TelegramApi {
    fn new(token: String) -> Result<Self, ControlError> {
        validate_token(&token)?;
        // Fixed HTTPS endpoint, no redirects and no environment-provided proxy.
        let client = Client::builder().https_only(true).redirect(Policy::none()).no_proxy()
            .connect_timeout(Duration::from_secs(10)).timeout(REQUEST_TIMEOUT)
            .build().map_err(|_| ControlError::new("Unable to initialize Telegram HTTPS transport"))?;
        Ok(Self { token, client })
    }

    fn request(&self, method: &'static str) -> RequestBuilder {
        self.client.post(format!("{API}/bot{}/{method}", self.token))
    }

    fn parse_response(response: Response) -> TransportResult<Value> {
        let status = response.status().as_u16();
        let retry_header = response.headers().get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok()).and_then(|s| s.parse::<u64>().ok());
        let mut buffer = Vec::new();
        if response.take(MAX_RESPONSE + 1).read_to_end(&mut buffer).is_err() || buffer.len() as u64 > MAX_RESPONSE {
            return Err(TelegramFailure::from_response(status, None, retry_header));
        }
        let data = serde_json::from_slice::<Value>(&buffer).ok();
        if (200..300).contains(&status) && data.as_ref().and_then(|v| v.get("ok")).and_then(Value::as_bool) == Some(true) {
            if let Some(result) = data.as_ref().and_then(|v| v.get("result")) {
                return Ok(result.clone());
            }
        }
        Err(TelegramFailure::from_response(status, data.as_ref(), retry_header))
    }

    fn send(request: RequestBuilder) -> TransportResult<Value> {
        // All reqwest errors are discarded: their Debug and Display may include bot URLs.
        let response = request.send().map_err(|_| TelegramFailure::transient())?;
        Self::parse_response(response)
    }
}

impl Transport for TelegramApi {
    fn updates(&self, offset: Option<i64>, timeout: u32) -> TransportResult<Vec<Update>> {
        let mut body = json!({"timeout": timeout, "allowed_updates": ["message"]});
        if let Some(id) = offset { body["offset"] = json!(id); }
        let result = Self::send(self.request("getUpdates").timeout(Duration::from_secs(u64::from(timeout) + 8)).json(&body))?;
        let array = result.as_array().ok_or_else(TelegramFailure::transient)?;
        // Invalid individual records are not treated as commands.
        Ok(array.iter().filter_map(|v| serde_json::from_value::<Update>(v.clone()).ok()).collect())
    }

    fn message(&self, chat: i64, text: &str) -> TransportResult<()> {
        let result = Self::send(self.request("sendMessage").json(&json!({"chat_id": chat, "text": text})))?;
        if !result.is_object() { return Err(TelegramFailure::transient()); }
        Ok(())
    }

    fn menu(&self, chat: i64, text: &str, rows: &[Vec<&str>]) -> TransportResult<()> {
        let keyboard: Vec<Vec<Value>> = rows.iter().map(|row| row.iter().map(|text| json!({"text": text})).collect()).collect();
        let markup = json!({
            "keyboard": keyboard,
            "resize_keyboard": true,
            "is_persistent": true,
        });
        let result = Self::send(self.request("sendMessage").json(&json!({"chat_id": chat, "text": text, "reply_markup": markup})))?;
        if !result.is_object() { return Err(TelegramFailure::transient()); }
        Ok(())
    }

    fn photo(&self, chat: i64, frame: Frame, target: Option<&str>) -> TransportResult<()> {
        if frame.width == 0 || frame.height == 0 || frame.png.len() > MAX_PHOTO || !frame.png.starts_with(PNG_SIGNATURE) {
            return Err(TelegramFailure::transient());
        }
        let size = format!("{} × {} px", frame.width, frame.height);
        let caption = target.map_or_else(|| size.clone(), |id| format!("{id}: {size}"));
        let photo = multipart::Part::bytes(frame.png).file_name("screen.png")
            .mime_str("image/png").map_err(|_| TelegramFailure::transient())?;
        let form = multipart::Form::new().text("chat_id", chat.to_string()).text("caption", caption).part("photo", photo);
        let result = Self::send(self.request("sendPhoto").multipart(form))?;
        if !result.is_object() { return Err(TelegramFailure::transient()); }
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Devices,
    Select(Option<String>),
    Status,
    Screen,
    Tap(u32, u32),
    Swipe(u32, u32, u32, u32, u32),
    Key(ControlKey),
    Start,
    Stop,
    Help,
    Menu,
    CalculatorHelp,
    Extension(String),
}

fn integer(raw: &str, max: u32) -> Option<u32> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) { return None; }
    let n: u32 = raw.parse().ok()?;
    (n <= max).then_some(n)
}

fn coordinate(raw: &str) -> Option<u32> { integer(raw, MAX_COORDINATE) }

fn command(text: &str) -> Option<Command> {
    if text.len() > 128 { return None; }
    let args: Vec<_> = text.split_ascii_whitespace().collect();
    match args.as_slice() {
        ["/devices"] => Some(Command::Devices),
        ["/select", id] if id.len() <= 32 && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-')) => Some(Command::Select(Some((*id).into()))),
        ["/status"] => Some(Command::Status),
        ["/screen"] => Some(Command::Screen),
        ["/tap", x, y] => Some(Command::Tap(coordinate(x)?, coordinate(y)?)),
        ["/swipe", x1, y1, x2, y2] => Some(Command::Swipe(coordinate(x1)?, coordinate(y1)?, coordinate(x2)?, coordinate(y2)?, 350)),
        ["/swipe", x1, y1, x2, y2, duration] => {
            let ms = integer(duration, 5_000)?;
            if ms < 50 { return None; }
            Some(Command::Swipe(coordinate(x1)?, coordinate(y1)?, coordinate(x2)?, coordinate(y2)?, ms))
        }
        ["/back"] => Some(Command::Key(ControlKey::Back)),
        ["/home"] => Some(Command::Key(ControlKey::Home)),
        ["/start"] => Some(Command::Start),
        ["/stop"] => Some(Command::Stop),
        ["/help"] => Some(Command::Help),
        ["/menu"] => Some(Command::Menu),
        ["/calc"] => Some(Command::CalculatorHelp),
        _ => None,
    }
}

fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).ok().and_then(|d| i64::try_from(d.as_secs()).ok()).unwrap_or(0)
}

fn direct_private(update: Update, started: i64, now: i64) -> Option<(i64, String)> {
    let message: Message = serde_json::from_value(update.message?).ok()?;
    let sender = message.from?;
    if sender.is_bot || sender.id <= 0
        || message.chat.kind != "private" || message.chat.id != sender.id
        || message.forward_origin.is_some() || message.forward_date.is_some() || message.is_automatic_forward
        || message.via_bot.is_some() || message.sender_chat.is_some()
        || message.date < started || message.date < now.saturating_sub(MAX_COMMAND_AGE_SECS)
        || message.date > now.saturating_add(30)
    {
        return None;
    }
    Some((message.chat.id, message.text?))
}

fn accepted(update: Update, allowed: &BTreeSet<i64>, started: i64, now: i64) -> Option<(i64, Command)> {
    let (chat, text) = direct_private(update, started, now)?;
    if !allowed.contains(&chat) { return None; }
    // Ignore arbitrary text, including passwords/OTPs. Only command-like input can
    // receive help; never echo even a malformed command or unknown argument.
    if !text.trim_start().starts_with('/') { return None; }
    let intent = command(&text).unwrap_or_else(|| {
        // Invalid arguments to built-in commands are never forwarded to extensions.
        let head = text.split_ascii_whitespace().next().unwrap_or_default();
        if head == "/select" { return Command::Select(None); } // Invalid selection clears the old target.
        if text.len() <= 512 && !matches!(head, "/devices" | "/status" | "/screen" | "/tap" | "/swipe" | "/home" | "/back" | "/start" | "/stop" | "/help" | "/menu" | "/calc") {
            Command::Extension(text.clone())
        } else {
            Command::Help
        }
    });
    Some((chat, intent))
}

fn limited_status(text: &str) -> String {
    // Conservative UTF-16 budget (under the Telegram 4096-character maximum).
    let mut output = String::new();
    let mut units = 0;
    for ch in text.chars() {
        let n = ch.len_utf16();
        if units + n > 3_900 { output.push('…'); return output; }
        units += n;
        output.push(ch);
    }
    if output.trim().is_empty() { "Состояние недоступно".into() } else { output }
}

const CALCULATORS: [(&str, &str); 3] = [
    ("/calc_time", "/calc_time <мин> <бонус%> — время с бонусом скорости"),
    ("/calc_resources", "/calc_resources <цель> <запас> <в_час> — время накопления ресурсов"),
    ("/calc_train", "/calc_train <количество> <сек/ед> <очередей> — время обучения"),
];

fn calculator_help(extension: Option<&dyn BotExtension>) -> String {
    let mut lines = vec!["Калькуляторы (значения задаёте вы; это оценки, без доступа к реальным игровым данным):"];
    for (name, description) in CALCULATORS {
        if extension.is_some_and(|e| e.accepts(name)) { lines.push(description); }
    }
    if lines.len() == 1 { "Калькуляторы не подключены.".into() } else { lines.join("\n") }
}

fn menu_rows(extension: Option<&dyn BotExtension>, device: bool) -> Vec<Vec<&'static str>> {
    let mut rows = if device { vec![vec!["/status", "/screen"], vec!["/start", "/stop"], vec!["/back", "/home"]] } else { vec![vec!["/status"]] };
    // Parameterized operations appear with syntax in help, not as misleading
    // one-touch actions. Every button is an exact supported command.
    if let Some(ext) = extension {
        for names in [["/inspectgame"].as_slice(), ["/citydemo","/worldplan"].as_slice(), ["/plan", "/profiles", "/profile"].as_slice(), ["/tasks", "/today", "/resources"].as_slice(), ["/report", "/audit", "/tracker"].as_slice(), ["/reminders", "/reminders_due"].as_slice(), ["/reminders_on", "/reminders_off"].as_slice(), ["/linked", "/linked_tasks", "/linked_resources"].as_slice(), ["/linked_today", "/linked_report", "/linked_audit"].as_slice()] {
            let row = names.iter().copied().filter(|name| (device || *name != "/inspectgame") && ext.accepts(name)).collect::<Vec<_>>();
            if !row.is_empty() { rows.push(row); }
        }
        if CALCULATORS.iter().any(|(name, _)| ext.accepts(name)) { rows.push(vec!["/calc"]); }
    }
    rows.push(vec!["/help", "/menu"]);
    rows
}

fn help_text(extension: Option<&dyn BotExtension>, device: bool) -> String {
    let mut text = if device { HELP } else { PLANNER_HELP }.to_owned();
    if extension.is_some_and(|e| CALCULATORS.iter().any(|(name, _)| e.accepts(name))) { text.push_str("\n/calc — справка по калькуляторам"); }
    if let Some(extra) = extension.and_then(|e| e.help()) {
        text.push_str("\n\n");
        text.push_str(extra);
    }
    limited_status(&text)
}

fn perform(transport: &dyn Transport, control: Option<&dyn Control>, chat: i64, action: Command, extension: Option<&dyn BotExtension>) -> TransportResult<()> {
    // Never return raw adapter errors through Telegram.
    const FAILED: &str = "Не удалось выполнить команду. Проверьте локальное состояние перед повтором.";
    let device=control.is_some();
    // No adapter exists in planner-only mode. Even a stale keyboard or an
    // extension claiming the old inspection command cannot invoke a device.
    if !device && matches!(action, Command::Devices | Command::Select(_) | Command::Status | Command::Screen | Command::Tap(..) | Command::Swipe(..) | Command::Key(_) | Command::Start | Command::Stop) {
        return transport.message(chat, PLANNER_ONLY);
    }
    match action {
        Command::Help | Command::Devices | Command::Select(_) => transport.message(chat, &help_text(extension,device)),
        Command::Menu => transport.menu(chat, &help_text(extension,device), &menu_rows(extension,device)),
        Command::CalculatorHelp => transport.message(chat, &calculator_help(extension)),
        Command::Extension(text) => {
            let head = text.split_ascii_whitespace().next().unwrap_or_default();
            if !device && head == "/inspectgame" { return transport.message(chat, PLANNER_ONLY); }
            // Authentication and arbitrary input commands are not an extension
            // route, even if a future adapter claims those names.
            let ext = extension.filter(|e| !matches!(head, "/id" | "/login" | "/signin" | "/sign_in" | "/auth" | "/password" | "/token" | "/secret" | "/otp" | "/code" | "/verify" | "/pin" | "/email" | "/pair" | "/type" | "/shell" | "/exec") && e.accepts(head));
            let mut sent = None;
            let handled = ext.is_some_and(|ext| ext.with_reply(chat, &text, &mut |reply| {
                if sent.is_none() { sent = Some(transport.message(chat, &limited_status(reply))); }
            }));
            if let Some(result)=sent { result } else if handled { Ok(()) }
            else { transport.message(chat,&help_text(extension,device)) }
        },
        Command::Status => match control.expect("device dispatch was checked").status() {
            Ok(text) => transport.message(chat, &limited_status(&text)),
            Err(_) => transport.message(chat, FAILED),
        },
        Command::Screen => match control.expect("device dispatch was checked").screenshot() {
            Ok(frame) if frame.width > 0 && frame.height > 0 && frame.png.len() <= MAX_PHOTO && frame.png.starts_with(PNG_SIGNATURE) => transport.photo(chat, frame, None),
            _ => transport.message(chat, FAILED),
        },
        action => {
            let Some(control) = control else { return transport.message(chat, PLANNER_ONLY); };
            let result = match action {
                Command::Tap(x, y) => control.tap(x, y),
                Command::Swipe(x1, y1, x2, y2, ms) => control.swipe(x1, y1, x2, y2, ms),
                Command::Key(key) => control.key(key),
                Command::Start => control.start(),
                Command::Stop => control.stop(),
                _ => unreachable!(),
            };
            transport.message(chat, if result.is_ok() { "Готово" } else { FAILED })
        }
    }
}

fn wait_or_stop(stop: &AtomicBool, mut wait: Duration) {
    let tick = Duration::from_millis(100);
    while !wait.is_zero() && !stop.load(Ordering::Acquire) {
        let interval = wait.min(tick);
        thread::sleep(interval);
        wait = wait.saturating_sub(interval);
    }
}

fn run_loop(transport: &dyn Transport, allowed: &BTreeSet<i64>, control: Option<&dyn Control>, stop: &AtomicBool, extension: Option<&dyn BotExtension>) -> Result<(), ControlError> {
    poll(transport, allowed, stop, |chat, action| perform(transport, control, chat, action, extension))
}

fn poll(transport: &dyn Transport, allowed: &BTreeSet<i64>, stop: &AtomicBool, dispatch: impl Fn(i64, Command) -> TransportResult<()>) -> Result<(), ControlError> {
    if stop.load(Ordering::Acquire) { return Ok(()); }
    let started = unix_now();
    let mut backoff = Duration::from_secs(1);
    // A negative offset retrieves the tail and discards previous pending updates.
    // Never execute the returned backlog tail; establish a fresh offset first.
    let mut offset = loop {
        match transport.updates(Some(-1), 0) {
            Ok(old) => {
                let latest = old.into_iter().map(|u| u.update_id).filter(|id| *id >= 0).max();
                break latest.map(|id| id.checked_add(1).ok_or_else(|| ControlError::new("Telegram update ID overflow"))).transpose()?;
            },
            Err(error) if error.kind == FailureKind::Permanent => return Err(error.into_receiver_error()),
            Err(error) => {
                wait_or_stop(stop, error.delay(backoff));
                if stop.load(Ordering::Acquire) { return Ok(()); }
                backoff = (backoff * 2).min(Duration::from_secs(30));
            }
        }
    };
    backoff = Duration::from_secs(1);
    while !stop.load(Ordering::Acquire) {
        let mut batch = match transport.updates(offset, POLL_TIMEOUT) {
            Ok(updates) => { backoff = Duration::from_secs(1); updates }
            Err(error) if error.kind == FailureKind::Permanent => return Err(error.into_receiver_error()),
            Err(error) => {
                wait_or_stop(stop, error.delay(backoff));
                backoff = (backoff * 2).min(Duration::from_secs(30));
                continue;
            }
        };
        batch.sort_by_key(|u| u.update_id);
        for update in batch {
            if stop.load(Ordering::Acquire) { break; }
            if update.update_id < 0 || offset.is_some_and(|id| update.update_id < id) { continue; }
            offset = Some(update.update_id.checked_add(1).ok_or_else(|| ControlError::new("Telegram update ID overflow"))?);
            let Some((chat, action)) = accepted(update, allowed, started, unix_now()) else { continue; };
            // Deliberately one polling thread and serial device operations. Never
            // replay a control action or a send with an unknown delivery outcome.
            if let Err(error) = dispatch(chat, action) {
                if error.kind == FailureKind::RateLimit { wait_or_stop(stop, error.delay(Duration::from_secs(5))); }
            }
        }
    }
    Ok(())
}

fn random_challenge() -> Result<String, ControlError> {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| ControlError::new("Не удалось создать случайный код проверки"))?;
    let hex = b"0123456789abcdef";
    let mut challenge = String::with_capacity(32);
    for value in random {
        challenge.push(hex[usize::from(value >> 4)] as char);
        challenge.push(hex[usize::from(value & 15)] as char);
    }
    Ok(challenge)
}

fn discover_with<F, G>(transport: &dyn Transport, stop: &AtomicBool, on_ready: F, generate: G) -> Result<Option<i64>, ControlError>
where F: FnOnce(&str), G: FnOnce() -> Result<String, ControlError> {
    if stop.load(Ordering::Acquire) { return Ok(None); }
    // Pairing is deliberately exclusive with ordinary long polling. Discard old
    // commands BEFORE generating/displaying the challenge to prevent racing a quick reply.
    let old = transport.updates(Some(-1), 0).map_err(|e| e.into_receiver_error())?;
    if stop.load(Ordering::Acquire) { return Ok(None); }
    let mut offset = old.into_iter().map(|u| u.update_id).filter(|id| *id >= 0).max()
        .map(|id| id.checked_add(1).ok_or_else(|| ControlError::new("Telegram update ID overflow"))).transpose()?;
    let challenge = generate()?;
    let expected = format!("/id {challenge}");
    let started = unix_now();
    let deadline = Instant::now() + DISCOVERY_WINDOW;
    on_ready(&challenge);
    let mut backoff = Duration::from_secs(1);
    while !stop.load(Ordering::Acquire) && Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let mut batch = match transport.updates(offset, remaining.as_secs().clamp(1, 5) as u32) {
            Ok(updates) => { backoff = Duration::from_secs(1); updates }
            Err(error) if error.kind == FailureKind::Permanent => return Err(error.into_receiver_error()),
            Err(error) => {
                wait_or_stop(stop, error.delay(backoff).min(deadline.saturating_duration_since(Instant::now())));
                backoff = (backoff * 2).min(Duration::from_secs(20));
                continue;
            }
        };
        batch.sort_by_key(|u| u.update_id);
        for update in batch {
            if stop.load(Ordering::Acquire) || Instant::now() >= deadline { return Ok(None); }
            if update.update_id < 0 || offset.is_some_and(|id| update.update_id < id) { continue; }
            offset = Some(update.update_id.checked_add(1).ok_or_else(|| ControlError::new("Telegram update ID overflow"))?);
            if let Some((id, text)) = direct_private(update, started, unix_now()) {
                if text == expected {
                    // Return only the ID to the local UI. No reply or authorization.
                    // A subsequent ordinary bot startup discards its backlog again.
                    return Ok(Some(id));
                }
            }
        }
    }
    Ok(None)
}

/// One-time, local-only Telegram ID discovery. Stop ordinary polling first. After
/// old updates are discarded, a cryptographically random 32-character challenge
/// is delivered via `on_ready`; display `/id <challenge>` locally and return
/// quickly from the callback. A fresh exact direct-private command yields its
/// sender ID. No Telegram reply, device action, or allowlist mutation occurs.
/// The 120-second window excludes setup and may finish after an in-flight poll.
/// `Ok(None)` means cancelled or expired; `Ok(Some(id))` is not authorization.
pub fn discover_user_id<F>(token: &str, stop: Arc<AtomicBool>, on_ready: F) -> Result<Option<i64>, ControlError>
where F: FnOnce(&str) {
    let api = TelegramApi::new(token.to_owned())?;
    discover_with(&api, stop.as_ref(), on_ready, random_challenge)
}

/// Run manual control until the stop flag is set. Long-poll requests are bounded
/// by a forty-second transport timeout; waits check the flag every 100ms. No
/// bot method initiates a login or handles passwords/verification codes.
pub fn run_bot(config: BotConfig, control: Arc<dyn Control>, stop: Arc<AtomicBool>) -> Result<(), ControlError> {
    run_configured_bot(config, Some(control), stop, None)
}

/// Start the same private manual bot with an optional, explicitly supplied command extension.
pub fn run_bot_with_extension(config: BotConfig, control: Arc<dyn Control>, stop: Arc<AtomicBool>, extension: Arc<dyn BotExtension>) -> Result<(), ControlError> {
    run_configured_bot(config, Some(control), stop, Some(extension))
}

/// Run the same allowlisted private polling transport with only offline
/// planner modules. No device handle crosses this entry point.
pub fn run_planner_bot(config: BotConfig, stop: Arc<AtomicBool>, extension: Arc<dyn BotExtension>) -> Result<(), ControlError> {
    run_configured_bot(config, None, stop, Some(extension))
}

fn run_configured_bot(config: BotConfig, control: Option<Arc<dyn Control>>, stop: Arc<AtomicBool>, extension: Option<Arc<dyn BotExtension>>) -> Result<(), ControlError> {
    validate_token(&config.token)?;
    if config.allowed_user_ids.is_empty() || config.allowed_user_ids.iter().any(|id| *id <= 0) {
        return Err(ControlError::new("A nonempty positive Telegram user allowlist is required"));
    }
    let api = TelegramApi::new(config.token)?;
    run_loop(&api, &config.allowed_user_ids, control.as_deref(), stop.as_ref(), extension.as_deref())
}

#[cfg(test)]
mod tests;
