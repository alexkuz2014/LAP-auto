//! Group transport: no global device, planner extension, arbitrary text, or fallback.
use super::*;

const HELP_SCOPED: &str = "Ручное управление группой. /devices показывает только назначенные вам ID. Сначала отправьте /select ID, например /select device-1. Без выбора команды не выполняются.\n/status, /screen, /back, /home, /start и /stop относятся только к выбранному ID.\n/tap X Y и /swipe X1 Y1 X2 Y2 [МС] используют пиксели выбранного экрана. Локальный приватный режим снимает доступ. Не отправляйте пароли или коды.";
const DENIED: &str =
    "Устройство не выбрано или недоступно. Проверьте /devices и явно отправьте /select ID.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceAction {
    Status,
    Screen,
    Tap(u32, u32),
    Swipe(u32, u32, u32, u32, u32),
    Key(ControlKey),
    Start,
    Stop,
}
pub enum DeviceResponse {
    Text(String),
    Photo { target: String, frame: Frame },
    Done { target: String },
}

/// Trusted adapter, not an authentication source. Sender comes exclusively
/// from the transport's allowlisted, direct-private, freshness-checked update.
/// Dispatch must pin one exact target through synchronous delivery. The
/// adapter may call the callback at most once, while its privacy lease is held.
pub trait ScopedDeviceControl: Send + Sync {
    /// A grant set must match the polling configuration and be claimed only once.
    fn begin_polling(&self, allowed: &BTreeSet<i64>) -> Result<(), ControlError>;
    fn end_polling(&self) -> Result<(), ControlError>;
    fn devices(&self, user: i64) -> Vec<String>;
    fn select(&self, user: i64, target: Option<&str>) -> Result<(), ControlError>;
    fn dispatch(
        &self,
        user: i64,
        action: DeviceAction,
        deliver: &mut dyn FnMut(DeviceResponse),
    ) -> Result<(), ControlError>;
}

pub(super) fn perform_scoped(
    transport: &dyn Transport,
    devices: &dyn ScopedDeviceControl,
    stop: &AtomicBool,
    chat: i64,
    command: Command,
) -> TransportResult<()> {
    if stop.load(Ordering::Acquire) {
        return Ok(());
    }
    let action = match command {
        Command::Devices => {
            let ids = devices.devices(chat);
            let text = if ids.is_empty() {
                "Нет доступных устройств.".to_owned()
            } else {
                format!("Доступные ID:\n{}\nВыберите: /select ID", ids.join("\n"))
            };
            return transport.message(chat, &limited_status(&text));
        }
        Command::Select(id) => {
            let ok = devices.select(chat, id.as_deref()).is_ok();
            return match id {
                Some(id) if ok => transport.message(chat, &format!("Выбрано устройство: {id}")),
                _ => transport.message(chat, DENIED),
            };
        }
        Command::Menu => {
            return transport.menu(
                chat,
                HELP_SCOPED,
                &[
                    vec!["/devices", "/status", "/screen"],
                    vec!["/back", "/home"],
                    vec!["/start", "/stop"],
                    vec!["/help", "/menu"],
                ],
            )
        }
        Command::Help | Command::Extension(_) | Command::CalculatorHelp => {
            return transport.message(chat, HELP_SCOPED)
        }
        Command::Status => DeviceAction::Status,
        Command::Screen => DeviceAction::Screen,
        Command::Start => DeviceAction::Start,
        Command::Stop => DeviceAction::Stop,
        Command::Key(key) => DeviceAction::Key(key),
        Command::Tap(x, y) => DeviceAction::Tap(x, y),
        Command::Swipe(x, y, x2, y2, ms) => DeviceAction::Swipe(x, y, x2, y2, ms),
    };
    let mut sent = None;
    let _ = devices.dispatch(chat, action, &mut |reply| {
        if sent.is_some() || stop.load(Ordering::Acquire) {
            return;
        }
        // Never queue a private frame outside the lease. Send is synchronous;
        // never retry a device action or a send with unknown delivery outcome.
        sent = Some(match reply {
            DeviceResponse::Photo { target, frame }
                if frame.width > 0
                    && frame.height > 0
                    && frame.png.len() <= MAX_PHOTO
                    && frame.png.starts_with(PNG_SIGNATURE) =>
            {
                transport.photo(chat, frame, Some(&target))
            }
            DeviceResponse::Photo { .. } => transport.message(chat, DENIED),
            DeviceResponse::Text(text) => transport.message(chat, &limited_status(&text)),
            DeviceResponse::Done { target } => {
                transport.message(chat, &format!("{target}: готово"))
            }
        });
    });
    if let Some(result) = sent {
        result
    } else if stop.load(Ordering::Acquire) {
        Ok(())
    } else {
        transport.message(chat, DENIED)
    }
}

/// Explicit group polling; never shares the single-AVD adapter or extensions.
/// Caller's local teardown revokes and drains device grants before local use.
pub fn run_scoped_bot(
    config: BotConfig,
    devices: Arc<dyn ScopedDeviceControl>,
    stop: Arc<AtomicBool>,
) -> Result<(), ControlError> {
    if config.allowed_user_ids.is_empty() || config.allowed_user_ids.iter().any(|id| *id <= 0) {
        return Err(ControlError::new(
            "A nonempty positive Telegram user allowlist is required",
        ));
    }
    let api = TelegramApi::new(config.token)?;
    run_scoped_transport(&api, &config.allowed_user_ids, devices.as_ref(), &stop)
}

fn run_scoped_transport(api: &dyn Transport, allowed: &BTreeSet<i64>, devices: &dyn ScopedDeviceControl, stop: &AtomicBool) -> Result<(), ControlError> {
    devices.begin_polling(allowed)?;
    // Even on permanent poll errors, retire this grant set and its selections.
    let result = poll(api, allowed, stop, |chat, action| {
        perform_scoped(api, devices, stop, chat, action)
    });
    devices.end_polling()?;
    result
}

/// Opt-in compile-time test support only: feeds the real poll/parser and
/// synchronous delivery code synthetic JSON updates, without opening a socket.
/// `None` represents an HTTP/API 409 receiver conflict. No alternate production
/// endpoint or authorization path is introduced.
#[cfg(feature="scoped-fixture")]
pub fn run_scoped_fixture<P, R>(config: BotConfig, devices: Arc<dyn ScopedDeviceControl>, stop: Arc<AtomicBool>, poll_fn: P, reply_fn: R) -> Result<(), ControlError>
where P: Fn(Option<i64>, u32) -> Option<String>, R: Fn(i64, &str, Option<Frame>) {
    validate_token(&config.token)?;
    if config.allowed_user_ids.is_empty() || config.allowed_user_ids.iter().any(|id| *id <= 0) { return Err(ControlError::new("Invalid fixture allowlist")); }
    struct Fixture<P,R>(P,R);
    impl<P,R> Transport for Fixture<P,R>
    where P: Fn(Option<i64>, u32)->Option<String>, R: Fn(i64,&str,Option<Frame>) {
        fn updates(&self,offset:Option<i64>,timeout:u32)->TransportResult<Vec<Update>> {
            match (self.0)(offset,timeout) {
                Some(json)=>serde_json::from_str(&json).map_err(|_|TelegramFailure::from_response(400,None,None)),
                None=>Err(TelegramFailure::from_response(409,None,None)),
            }
        }
        fn message(&self,chat:i64,text:&str)->TransportResult<()> { (self.1)(chat,text,None); Ok(()) }
        fn photo(&self,chat:i64,frame:Frame,target:Option<&str>)->TransportResult<()> { (self.1)(chat,target.unwrap_or(""),Some(frame)); Ok(()) }
    }
    run_scoped_transport(&Fixture(poll_fn,reply_fn),&config.allowed_user_ids,devices.as_ref(),&stop)
}
