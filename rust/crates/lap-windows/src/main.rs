//! Native Windows GUI. All credentials stay in process memory. Network and
//! emulator work run off the UI thread; there is no automatic screen capture.
#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

use eframe::egui;
use lap_core::{discover_user_id, parse_allowlist, run_bot_with_extension, validate_token, BotConfig, Control, ControlError, ControlKey, Frame};
use lap_emulator::{list_avds, EmulatorConfig, ManagedEmulator};
use lap_planner::LocalPlanner;
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering},
        mpsc::{self, Receiver, Sender},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

const IDLE: u8 = 0;
const REMOTE: u8 = 1;
const PREVIEW: u8 = 2;
const LOGIN: u8 = 3;
const TRANSITION: u8 = 4;
const MAX_PREVIEW_PIXELS: u64 = 16_777_216;

struct Privacy {
    mode: AtomicU8,
    epoch: AtomicU64,
    gate: Mutex<()>,
}

impl Default for Privacy {
    fn default() -> Self {
        Self { mode: AtomicU8::new(IDLE), epoch: AtomicU64::new(0), gate: Mutex::new(()) }
    }
}

impl Privacy {
    fn set(&self, mode: u8) -> u64 {
        // Deny the former operation before changing the generation. The
        // worker checks both again after acquiring the shared operation gate.
        self.mode.store(mode, Ordering::SeqCst);
        self.epoch.fetch_add(1, Ordering::SeqCst) + 1
    }
    fn mode(&self) -> u8 { self.mode.load(Ordering::SeqCst) }
    fn epoch(&self) -> u64 { self.epoch.load(Ordering::SeqCst) }
    fn preview(&self, epoch: u64) -> bool {
        self.mode() == PREVIEW && self.epoch() == epoch
    }
}

/// Even during the time a long poll is stopping, remote capture/control is
/// denied immediately. Both local and remote operations use the same lock.
struct RemoteControl {
    inner: Arc<dyn Control>,
    privacy: Arc<Privacy>,
}
impl RemoteControl {
    fn call<T>(&self, action: impl FnOnce(&dyn Control) -> Result<T, ControlError>) -> Result<T, ControlError> {
        let denied = || ControlError::new("Локальный режим приватности: Telegram приостановлен.");
        if self.privacy.mode() != REMOTE { return Err(denied()); }
        let _guard = self.privacy.gate.lock().map_err(|_| denied())?;
        if self.privacy.mode() != REMOTE { return Err(denied()); }
        let result = action(self.inner.as_ref());
        // In-flight screenshots are dropped if a privacy transition began.
        if self.privacy.mode() != REMOTE { return Err(denied()); }
        result
    }
}
impl Control for RemoteControl {
    fn status(&self) -> Result<String, ControlError> { self.call(|c| c.status()) }
    fn screenshot(&self) -> Result<Frame, ControlError> { self.call(|c| c.screenshot()) }
    fn tap(&self, x: u32, y: u32) -> Result<(), ControlError> { self.call(|c| c.tap(x,y)) }
    fn swipe(&self, x1: u32, y1: u32, x2: u32, y2: u32, ms: u32) -> Result<(), ControlError> {
        self.call(|c| c.swipe(x1,y1,x2,y2,ms))
    }
    fn key(&self, key: ControlKey) -> Result<(), ControlError> { self.call(|c| c.key(key)) }
    fn start(&self) -> Result<(), ControlError> { self.call(|c| c.start()) }
    fn stop(&self) -> Result<(), ControlError> { self.call(|c| c.stop()) }
}

#[derive(Clone)]
struct LaunchSettings {
    path: PathBuf,
    avd: String,
    grpc_port: u16,
    headless: bool,
}
impl LaunchSettings {
    fn config(&self) -> EmulatorConfig {
        EmulatorConfig {
            emulator_path: self.path.clone(), avd_name: self.avd.clone(),
            grpc_port: self.grpc_port, headless: self.headless,
        }
    }
}
#[derive(Clone)]
struct RuntimeInfo {
    control: Arc<dyn Control>,
    settings: LaunchSettings,
    ready: bool,
}

struct PreviewPixels {
    rgba: Vec<u8>,
    width: u32,
    height: u32,
}
impl PreviewPixels {
    fn decode(frame: Frame) -> Result<Self, ControlError> {
        if frame.width == 0 || frame.height == 0
            || u64::from(frame.width) * u64::from(frame.height) > MAX_PREVIEW_PIXELS
            || frame.png.len() < 24 || frame.png.len() > 10 * 1024 * 1024
            || !frame.png.starts_with(b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR")
        { return Err(ControlError::new("Недопустимый размер кадра.")); }
        // Check the PNG's own IHDR *before* decoding untrusted dimensions.
        let width = u32::from_be_bytes(frame.png[16..20].try_into().unwrap());
        let height = u32::from_be_bytes(frame.png[20..24].try_into().unwrap());
        if (width, height) != (frame.width, frame.height) {
            return Err(ControlError::new("Размер кадра не совпадает."));
        }
        let image = image::load_from_memory_with_format(&frame.png, image::ImageFormat::Png)
            .map_err(|_| ControlError::new("Не удалось прочитать PNG."))?.to_rgba8();
        if image.dimensions() != (width, height) {
            return Err(ControlError::new("Размер кадра не совпадает."));
        }
        Ok(Self { rgba: image.into_raw(), width, height })
    }
}

enum Work {
    Reconfigure(LaunchSettings),
    ListAvds(PathBuf),
    Stop,
    Status,
    Barrier(u64),
    Refresh(u64),
    Tap(u64, u32, u32),
    Swipe(u64, u32, u32, u32, u32),
    Key(u64, ControlKey),
    Shutdown,
}

enum PairingOutcome { Found(i64), NoMatch, Failed }

enum Event {
    Runtime(Option<RuntimeInfo>, bool),
    Avds(PathBuf, Result<Vec<String>, ControlError>),
    Status(String),
    PreviewReady(u64),
    Frame(u64, Result<PreviewPixels, ControlError>),
    LocalAction(u64, bool),
    BotStopped(bool),
    PairingReady(String),
    PairingFinished(PairingOutcome),
}

fn safe_status(status: String) -> String {
    status.chars().filter(|ch| !ch.is_control() || *ch == '\n').take(400).collect()
}
fn local_call<T>(runtime: &Option<RuntimeInfo>, privacy: &Privacy, epoch: u64,
    action: impl FnOnce(&dyn Control) -> Result<T, ControlError>) -> Result<T, ControlError> {
    let denied = || ControlError::new("Локальный просмотр закрыт или эмулятор недоступен.");
    if !privacy.preview(epoch) { return Err(denied()); }
    let _guard = privacy.gate.lock().map_err(|_| denied())?;
    if !privacy.preview(epoch) { return Err(denied()); }
    let r = runtime.as_ref().filter(|r| r.ready && r.settings.headless).ok_or_else(denied)?;
    let result = action(r.control.as_ref());
    if !privacy.preview(epoch) { return Err(denied()); }
    result
}

fn emulator_worker(rx: Receiver<Work>, tx: Sender<Event>, privacy: Arc<Privacy>) {
    let mut runtime: Option<RuntimeInfo> = None;
    while let Ok(work) = rx.recv() {
        match work {
            Work::ListAvds(path) => {
                // The explicit local probe never touches a running Android
                // session or starts Telegram.
                let result = if runtime.is_none() && privacy.mode() == IDLE {
                    list_avds(&path)
                } else { Err(ControlError::new("Stop the runtime before AVD discovery.")) };
                let _ = tx.send(Event::Avds(path, result));
            }
            Work::Reconfigure(settings) => {
                // Frontend only sends this after the Telegram worker exits. A
                // failed stop never starts another child against the same AVD.
                let Ok(_guard) = privacy.gate.lock() else {
                    let _ = tx.send(Event::Runtime(runtime.clone(), false));
                    continue;
                };
                if privacy.mode() != TRANSITION { continue; }
                if let Some(old) = runtime.as_mut() {
                    if old.control.stop().is_err() {
                        old.ready = false;
                        let _ = tx.send(Event::Runtime(runtime.clone(), false));
                        continue;
                    }
                }
                runtime = None;
                match ManagedEmulator::new(settings.config()) {
                    Ok(emulator) => {
                        let ctl: Arc<dyn Control> = Arc::new(emulator);
                        if ctl.start().is_ok() {
                            runtime = Some(RuntimeInfo { control: ctl, settings, ready: true });
                            let _ = tx.send(Event::Runtime(runtime.clone(), true));
                        } else {
                            // If cleanup is uncertain, keep a handle but don't
                            // enable Telegram, preview, or a duplicate launch.
                            if ctl.stop().is_err() {
                                runtime = Some(RuntimeInfo { control: ctl, settings, ready: false });
                            }
                            let _ = tx.send(Event::Runtime(runtime.clone(), false));
                        }
                    }
                    Err(_) => { let _ = tx.send(Event::Runtime(None, false)); }
                }
            }
            Work::Stop => {
                let Ok(_guard) = privacy.gate.lock() else {
                    let _ = tx.send(Event::Runtime(runtime.clone(), false));
                    continue;
                };
                let ok = runtime.as_ref().map_or(true, |r| r.control.stop().is_ok());
                if ok { runtime = None; } else if let Some(r) = runtime.as_mut() { r.ready = false; }
                let _ = tx.send(Event::Runtime(runtime.clone(), ok));
            }
            Work::Status => {
                let status = match privacy.gate.lock() {
                    Ok(_guard) => runtime.as_ref().map_or_else(
                        || "Эмулятор не запущен через LAP-auto.".to_owned(),
                        |r| r.control.status().map(safe_status).unwrap_or_else(|_| "Не удалось проверить состояние эмулятора.".to_owned()),
                    ),
                    Err(_) => "Проверка состояния недоступна.".to_owned(),
                };
                let _ = tx.send(Event::Status(status));
            }
            Work::Barrier(epoch) => {
                if privacy.gate.lock().is_ok() && privacy.epoch() == epoch {
                    let _ = tx.send(Event::PreviewReady(epoch));
                }
            }
            Work::Refresh(epoch) => {
                let result = local_call(&runtime, &privacy, epoch, |c| c.screenshot())
                    .and_then(PreviewPixels::decode);
                if privacy.preview(epoch) { let _ = tx.send(Event::Frame(epoch, result)); }
            }
            Work::Tap(epoch, x, y) => {
                let ok = local_call(&runtime, &privacy, epoch, |c| c.tap(x,y)).is_ok();
                let _ = tx.send(Event::LocalAction(epoch, ok));
            }
            Work::Swipe(epoch,x1,y1,x2,y2) => {
                let ok = local_call(&runtime, &privacy, epoch, |c| c.swipe(x1,y1,x2,y2,300)).is_ok();
                let _ = tx.send(Event::LocalAction(epoch, ok));
            }
            Work::Key(epoch, key) => {
                let ok = local_call(&runtime, &privacy, epoch, |c| c.key(key)).is_ok();
                let _ = tx.send(Event::LocalAction(epoch, ok));
            }
            Work::Shutdown => break,
        }
    }
    if let Some(r) = runtime.take() {
        if let Ok(_guard) = privacy.gate.lock() { let _ = r.control.stop(); }
    }
}

#[derive(PartialEq, Eq)]
enum BotState { Stopped, Running, Stopping }
enum Pending { Configure(LaunchSettings), Stop, Preview }
struct DisplayFrame { texture: egui::TextureHandle, width: u32, height: u32 }

struct LapApp {
    emulator_path: String,
    avd_name: String,
    avd_choices: Vec<String>,
    grpc_port: String,
    token: String,
    allowed: String,
    runtime: Option<RuntimeInfo>,
    privacy: Arc<Privacy>,
    worker: Sender<Work>,
    worker_join: Option<JoinHandle<()>>,
    rx: Receiver<Event>,
    tx: Sender<Event>,
    bot_state: BotState,
    bot_stop: Option<Arc<AtomicBool>>,
    pairing_stop: Option<Arc<AtomicBool>>,
    pairing_command: Option<String>,
    pairing_id: Option<i64>,
    planner: Arc<LocalPlanner>,
    pending: Option<Pending>,
    busy: bool,
    preview_busy: bool,
    display: Option<DisplayFrame>,
    drag_start: Option<(u32,u32)>,
    status: String,
}

fn default_emulator_path() -> String {
    let sdk = std::env::var_os("ANDROID_SDK_ROOT").or_else(|| std::env::var_os("ANDROID_HOME"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from).map(|p| p.join("Android").join("Sdk")));
    sdk.map(|p| p.join("emulator").join(if cfg!(windows) { "emulator.exe" } else { "emulator" }).to_string_lossy().into_owned())
        .unwrap_or_default()
}

impl LapApp {
    fn new() -> Self {
        let privacy = Arc::new(Privacy::default());
        let (worker, work_rx) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        let worker_tx = tx.clone();
        let worker_privacy = Arc::clone(&privacy);
        let join = thread::spawn(move || emulator_worker(work_rx, worker_tx, worker_privacy));
        Self {
            emulator_path: default_emulator_path(), avd_name: String::new(), avd_choices: Vec::new(), grpc_port: "0".into(),
            token: String::new(), allowed: String::new(), runtime: None, privacy, worker,
            worker_join: Some(join), rx, tx, bot_state: BotState::Stopped, bot_stop: None,
            pairing_stop: None, pairing_command: None, pairing_id: None,
            planner: Arc::new(LocalPlanner::default()), pending: None, busy: false, preview_busy: false, display: None, drag_start: None,
            status: "Настройте существующий AVD Android Studio. Запуск ничего не устанавливает.".into(),
        }
    }
    fn clear_preview(&mut self) {
        self.display = None;
        self.drag_start = None;
        self.preview_busy = false;
    }
    fn post(&mut self, work: Work) -> bool {
        if self.worker.send(work).is_err() {
            self.busy = false;
            self.preview_busy = false;
            self.privacy.set(IDLE);
            self.status = "Внутренний рабочий поток недоступен. Перезапустите LAP-auto.".into();
            false
        } else { true }
    }
    fn discover_avds(&mut self) {
        if self.runtime.is_some() || self.busy || self.bot_state != BotState::Stopped
            || self.privacy.mode() != IDLE { return; }
        let path = self.emulator_path.trim();
        if path.is_empty() { self.status = "Укажите путь к официальному emulator.exe из Android SDK.".into(); return; }
        let path = PathBuf::from(path);
        self.avd_choices.clear();
        self.busy = true;
        self.status = "Получаем список AVD из выбранного SDK…".into();
        self.post(Work::ListAvds(path));
    }
    fn launch_settings(&self, headless: bool) -> Option<LaunchSettings> {
        if let Some(runtime) = &self.runtime {
            let mut settings = runtime.settings.clone();
            settings.headless = headless;
            return Some(settings);
        }
        let path = self.emulator_path.trim();
        let avd = self.avd_name.trim();
        let grpc_port = self.grpc_port.trim().parse::<u16>().ok()?;
        if path.is_empty() || avd.is_empty() { return None; }
        Some(LaunchSettings { path: PathBuf::from(path), avd: avd.into(), grpc_port, headless })
    }
    fn transition(&mut self, pending: Pending) {
        self.privacy.set(TRANSITION);
        self.clear_preview();
        self.busy = true;
        if self.bot_state != BotState::Stopped {
            self.pending = Some(pending);
            self.stop_bot_flag();
            self.status = "Останавливаем Telegram. Дождитесь завершения перед локальным доступом.".into();
        } else { self.perform(pending); }
    }
    fn perform(&mut self, pending: Pending) {
        match pending {
            Pending::Configure(settings) => {
                self.status = if settings.headless { "Запуск скрытого эмулятора…" } else { "Запуск видимого окна Android…" }.into();
                self.post(Work::Reconfigure(settings));
            }
            Pending::Stop => { self.status = "Остановка эмулятора…".into(); self.post(Work::Stop); }
            Pending::Preview => {
                self.status = "Подготовка локального просмотра…".into();
                self.post(Work::Barrier(self.privacy.epoch()));
            }
        }
    }
    fn stop_bot_flag(&mut self) {
        if let Some(stop) = &self.bot_stop { stop.store(true, Ordering::SeqCst); }
        if self.bot_state != BotState::Stopped { self.bot_state = BotState::Stopping; }
    }
    fn start_bot(&mut self) {
        if self.bot_state != BotState::Stopped || self.busy || self.privacy.mode() != IDLE { return; }
        let Some(runtime) = self.runtime.as_ref().filter(|r| r.ready && r.settings.headless) else { return; };
        if validate_token(self.token.trim()).is_err() {
            self.status = "Укажите действительный токен отдельного Telegram-бота; токен не сохраняется.".into();
            return;
        }
        let Ok(ids) = parse_allowlist(self.allowed.trim()) else {
            self.status = "Укажите разрешённые числовые Telegram ID.".into(); return;
        };
        if ids.is_empty() { self.status = "Список разрешённых ID не может быть пуст.".into(); return; }
        let config = BotConfig { token: self.token.trim().into(), allowed_user_ids: ids };
        let control: Arc<dyn Control> = Arc::new(RemoteControl { inner: Arc::clone(&runtime.control), privacy: Arc::clone(&self.privacy) });
        let stop = Arc::new(AtomicBool::new(false));
        self.bot_stop = Some(Arc::clone(&stop));
        self.bot_state = BotState::Running;
        self.privacy.set(REMOTE);
        self.status = "Запущен поток Telegram; фактическое соединение проверяется фоновым опросом.".into();
        let tx = self.tx.clone();
        let planner = self.planner.clone();
        thread::spawn(move || {
            let ok = run_bot_with_extension(config, control, stop, planner).is_ok();
            let _ = tx.send(Event::BotStopped(ok));
        });
    }
    fn start_pairing(&mut self) {
        if self.bot_state != BotState::Stopped || self.busy || self.privacy.mode() != IDLE
            || self.pairing_stop.is_some() { return; }
        if validate_token(self.token.trim()).is_err() {
            self.status = "Укажите токен своего отдельного Telegram-бота.".into();
            return;
        }
        self.pairing_command = None;
        self.pairing_id = None;
        self.busy = true;
        let stop = Arc::new(AtomicBool::new(false));
        self.pairing_stop = Some(stop.clone());
        self.status = "Подготовка локальной проверки ID… Старые обновления этого бота будут пропущены.".into();
        let token = self.token.trim().to_owned();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let callback_tx = tx.clone();
            let result = discover_user_id(&token, stop, move |challenge| {
                // The core emits a fresh 32-character hex challenge only after
                // draining old updates. Never relay arbitrary message content.
                if challenge.len() == 32 && challenge.bytes().all(|b| b.is_ascii_hexdigit()) {
                    let _ = callback_tx.send(Event::PairingReady(format!("/id {challenge}")));
                }
            });
            let outcome = match result {
                Ok(Some(id)) if (1..=4_503_599_627_370_495).contains(&id) => PairingOutcome::Found(id),
                Ok(None) => PairingOutcome::NoMatch,
                _ => PairingOutcome::Failed,
            };
            let _ = tx.send(Event::PairingFinished(outcome));
        });
    }
    fn cancel_pairing(&mut self) {
        if let Some(stop) = &self.pairing_stop {
            stop.store(true, Ordering::SeqCst);
            self.pairing_command = None;
            self.pairing_id = None;
            self.status = "Отмена проверки ID… Дождитесь остановки опроса Telegram.".into();
        }
    }
    fn drain_events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                Event::Runtime(runtime, ok) => {
                    self.busy = false; self.clear_preview(); self.runtime = runtime;
                    let visible = self.runtime.as_ref().is_some_and(|r| !r.settings.headless);
                    self.privacy.set(if visible { LOGIN } else { IDLE });
                    self.status = if !ok {
                        "Операция эмулятора не подтверждена. Проверьте SDK/AVD и состояние; Telegram выключен."
                    } else if visible {
                        "Видимое окно Android запускается. Войдите в Google в официальном окне; локальные снимки и Telegram отключены."
                    } else if self.runtime.is_some() {
                        "Скрытый эмулятор запущен. Проверьте состояние перед использованием."
                    } else { "Эмулятор остановлен." }.into();
                }
                Event::Avds(path, result) => {
                    self.busy = false;
                    if path != PathBuf::from(self.emulator_path.trim()) {
                        self.avd_choices.clear();
                        self.status = "Путь SDK изменён. Обновите список AVD.".into();
                        continue;
                    }
                    match result {
                        Ok(names) if names.is_empty() => {
                            self.avd_choices.clear();
                            self.status = "Существующие AVD не найдены. Создайте устройство в Android Studio → Device Manager.".into();
                        }
                        Ok(names) => {
                            self.avd_choices = names;
                            if self.avd_choices.len() == 1 && self.avd_name.trim().is_empty() {
                                self.avd_name = self.avd_choices[0].clone();
                            }
                            self.status = format!("Найдено AVD: {}. Проверьте выбор перед запуском.", self.avd_choices.len());
                        }
                        Err(_) => {
                            self.avd_choices.clear();
                            self.status = "Не удалось получить список AVD. Проверьте путь к официальному SDK; при необходимости укажите имя вручную.".into();
                        }
                    }
                }
                Event::Status(status) => { self.status = status; }
                Event::PreviewReady(epoch) if self.privacy.mode() == TRANSITION && self.privacy.epoch() == epoch => {
                    self.privacy.set(PREVIEW); self.busy = false;
                    self.status = "Локальный просмотр: Telegram остановлен. Нажмите «Обновить кадр».".into();
                }
                Event::Frame(epoch, result) if self.privacy.preview(epoch) => {
                    self.preview_busy = false;
                    match result {
                        Ok(frame) => {
                            let image = egui::ColorImage::from_rgba_unmultiplied([frame.width as usize, frame.height as usize], &frame.rgba);
                            let texture = ctx.load_texture("manual-emulator-frame", image, egui::TextureOptions::LINEAR);
                            self.display = Some(DisplayFrame { texture, width: frame.width, height: frame.height });
                            self.status = "Кадр статический. Нажатие или свайп выполняется один раз; затем обновите кадр вручную.".into();
                        }
                        Err(_) => self.status = "Не удалось получить локальный кадр; убедитесь, что Android загрузился.".into(),
                    }
                }
                Event::LocalAction(epoch, ok) if self.privacy.preview(epoch) => {
                    self.preview_busy = false;
                    self.status = if ok { "Команда выполнена. Для нового кадра нажмите «Обновить кадр»." } else { "Локальная команда не выполнена. Проверьте состояние и обновите кадр." }.into();
                }
                Event::BotStopped(ok) => {
                    self.bot_state = BotState::Stopped; self.bot_stop = None;
                    if let Some(pending) = self.pending.take() { self.perform(pending); }
                    else {
                        self.privacy.set(IDLE);
                        self.status = if ok { "Telegram остановлен." } else { "Telegram остановлен с ошибкой. Проверьте токен и интернет; подробные данные не выводятся." }.into();
                    }
                }
                Event::PairingReady(command) => {
                    if self.pairing_stop.as_ref().is_some_and(|stop| !stop.load(Ordering::SeqCst)) {
                        self.pairing_command = Some(command);
                        self.status = "Отправьте показанную одноразовую команду своему боту в личном чате.".into();
                    }
                }
                Event::PairingFinished(outcome) => {
                    let Some(stop) = self.pairing_stop.take() else { continue; };
                    self.busy = false;
                    self.pairing_command = None;
                    if stop.load(Ordering::SeqCst) {
                        self.pairing_id = None;
                        self.status = "Проверка ID отменена.".into();
                    } else {
                        match outcome {
                            PairingOutcome::Found(id) => {
                                self.pairing_id = Some(id);
                                self.status = "ID получен локально. Он не добавлен в разрешённый список: проверьте и внесите вручную.".into();
                            }
                            PairingOutcome::NoMatch => self.status = "Проверка ID завершена без совпадения. Повторите при необходимости.".into(),
                            PairingOutcome::Failed => self.status = "Проверка ID не выполнена. Проверьте токен и соединение; сырые ответы не выводятся.".into(),
                        }
                    }
                }
                _ => {} // Stale privacy epoch; discard frame/action result.
            }
        }
    }
    fn request_frame(&mut self) {
        if self.privacy.mode() != PREVIEW || self.preview_busy { return; }
        self.clear_preview(); self.preview_busy = true;
        self.status = "Получаем один локальный кадр…".into();
        self.post(Work::Refresh(self.privacy.epoch()));
    }
    fn local_action(&mut self, work: Work) {
        if self.privacy.mode() != PREVIEW || self.preview_busy { return; }
        self.clear_preview(); self.preview_busy = true;
        self.post(work);
    }
    fn close_preview(&mut self) {
        self.privacy.set(IDLE); self.clear_preview();
        self.status = "Просмотр закрыт. Telegram остаётся остановленным до ручного запуска.".into();
    }
}
impl Drop for LapApp {
    fn drop(&mut self) {
        self.privacy.set(IDLE); self.stop_bot_flag();
        self.cancel_pairing();
        self.clear_preview(); self.token.clear();
        let _ = self.worker.send(Work::Shutdown);
        if let Some(join) = self.worker_join.take() { let _ = join.join(); }
    }
}

fn pixel_at(rect: egui::Rect, pos: egui::Pos2, width: u32, height: u32) -> (u32,u32) {
    let x = (((pos.x - rect.left()) / rect.width()) * width as f32).floor().clamp(0.0, (width - 1) as f32) as u32;
    let y = (((pos.y - rect.top()) / rect.height()) * height as f32).floor().clamp(0.0, (height - 1) as f32) as u32;
    (x,y)
}

impl eframe::App for LapApp {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.drain_events(ctx);
        ctx.request_repaint_after(Duration::from_millis(150));
        egui::TopBottomPanel::top("title").show(ctx, |ui| {
            ui.heading("LAP-auto · Android / Telegram");
            ui.label(&self.status);
        });
        egui::SidePanel::left("settings").resizable(true).default_width(345.0).show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.heading("Android Emulator");
                ui.add_enabled_ui(self.runtime.is_none() && !self.busy, |ui| {
                    ui.label("Путь к emulator.exe из Android SDK");
                    if ui.text_edit_singleline(&mut self.emulator_path).changed() { self.avd_choices.clear(); }
                    if ui.add_enabled(!self.emulator_path.trim().is_empty(), egui::Button::new("Найти AVD через Android SDK")).clicked() {
                        self.discover_avds();
                    }
                    ui.label("Имя существующего AVD");
                    if !self.avd_choices.is_empty() {
                        egui::ComboBox::from_id_salt("avd-choice")
                            .selected_text(if self.avd_name.is_empty() { "Выберите AVD" } else { self.avd_name.as_str() })
                            .show_ui(ui, |ui| {
                                for name in &self.avd_choices {
                                    ui.selectable_value(&mut self.avd_name, name.clone(), name.as_str());
                                }
                            });
                    }
                    ui.text_edit_singleline(&mut self.avd_name);
                    ui.label("Если список пуст, создайте AVD в Android Studio → Device Manager. Для Google-входа выберите официальный Google Play system image.");
                    ui.hyperlink_to("Официальная инструкция по AVD", "https://developer.android.com/studio/run/managing-avds");
                    ui.label("Ожидаемый локальный gRPC-порт (0 — авто)");
                    ui.text_edit_singleline(&mut self.grpc_port);
                });
                let visible = self.runtime.as_ref().is_some_and(|r| !r.settings.headless);
                if ui.add_enabled(!self.busy && (self.runtime.is_none() || visible), egui::Button::new(
                    if visible { "Вход завершён — закрыть видимое окно и запустить скрыто" } else { "Запустить скрытый эмулятор" }
                )).clicked() {
                    if let Some(settings) = self.launch_settings(true) { self.transition(Pending::Configure(settings)); }
                    else { self.status = "Заполните путь, AVD и порт (0–65535).".into(); }
                }
                if ui.add_enabled(!self.busy && !visible, egui::Button::new("Вход Google · видимое окно Android")).clicked() {
                    if let Some(settings) = self.launch_settings(false) { self.transition(Pending::Configure(settings)); }
                    else { self.status = "Заполните путь, AVD и порт (0–65535).".into(); }
                }
                ui.label("Вводите логин/пароль/коды только в официальном видимом Android UI. В режиме входа кадры отключены. Смена режима перезапускает тот же AVD без очистки данных.");
                if ui.add_enabled(!self.busy && self.runtime.is_some(), egui::Button::new("Остановить эмулятор")).clicked() { self.transition(Pending::Stop); }
                if ui.add_enabled(!self.busy, egui::Button::new("Проверить состояние")).clicked() { self.post(Work::Status); }
                ui.separator();
                ui.heading("Telegram");
                ui.add_enabled_ui(self.bot_state == BotState::Stopped && !self.busy, |ui| {
                    ui.label("Токен отдельного бота (не сохраняется на диск)");
                    if ui.add(egui::TextEdit::singleline(&mut self.token).password(true)).changed() {
                        self.pairing_id = None;
                    }
                    ui.label("Разрешённые числовые user ID через запятую");
                    ui.text_edit_singleline(&mut self.allowed);
                });
                let can_pair = !self.busy && self.bot_state == BotState::Stopped && self.privacy.mode() == IDLE
                    && self.pairing_stop.is_none();
                if ui.add_enabled(can_pair, egui::Button::new("Узнать свой Telegram ID локально")).clicked() {
                    self.start_pairing();
                }
                if let Some(command) = &self.pairing_command {
                    ui.label("В личном чате с ботом отправьте точную одноразовую команду:");
                    ui.monospace(command.as_str());
                    if ui.button("Копировать команду").clicked() { ui.ctx().copy_text(command.clone()); }
                }
                if let Some(stop) = &self.pairing_stop {
                    if ui.add_enabled(!stop.load(Ordering::SeqCst), egui::Button::new("Отменить проверку ID")).clicked() {
                        self.cancel_pairing();
                    }
                }
                if let Some(id) = self.pairing_id {
                    ui.monospace(format!("{id}"));
                    ui.label("Проверьте ID и вставьте вручную в поле разрешённых ID. Доступ пока не выдан.");
                    if ui.button("Копировать только ID").clicked() { ui.ctx().copy_text(id.to_string()); }
                    if ui.button("Скрыть ID").clicked() { self.pairing_id = None; }
                }
                ui.label(match self.bot_state { BotState::Stopped => "Статус: остановлен", BotState::Running => "Статус: поток запущен", BotState::Stopping => "Статус: останавливается…" });
                let can_start = !self.busy && self.bot_state == BotState::Stopped && self.privacy.mode() == IDLE
                    && self.runtime.as_ref().is_some_and(|r| r.settings.headless && r.ready);
                if ui.add_enabled(can_start, egui::Button::new("Запустить Telegram-бота")).clicked() { self.start_bot(); }
                if ui.add_enabled(self.bot_state == BotState::Running, egui::Button::new("Остановить Telegram-бота")).clicked() {
                    self.privacy.set(IDLE); self.stop_bot_flag(); self.status = "Останавливаем Telegram…".into();
                }
                ui.label("Только ручные команды от разрешённых ID в личном чате. Локальный вход и просмотр требуют остановки Telegram. Планировщик: /plan; данные только в памяти текущего запуска.");
            });
        });
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Локальный экран");
            if self.privacy.mode() == LOGIN {
                ui.label("Режим входа: снимки отключены. Используйте родное окно Android; закройте экраны учётной записи перед скрытым запуском.");
                return;
            }
            if self.privacy.mode() != PREVIEW {
                let allowed = !self.busy && self.runtime.as_ref().is_some_and(|r| r.ready && r.settings.headless);
                if ui.add_enabled(allowed, egui::Button::new("Открыть локальный просмотр (остановит Telegram)")).clicked() {
                    self.transition(Pending::Preview);
                }
                ui.label("Кадры не запрашиваются автоматически и не отправляются из локального просмотра.");
                return;
            }
            ui.horizontal(|ui| {
                if ui.button("Закрыть просмотр").clicked() { self.close_preview(); }
                if ui.add_enabled(!self.preview_busy, egui::Button::new("Обновить кадр")).clicked() { self.request_frame(); }
                let epoch = self.privacy.epoch();
                if ui.add_enabled(!self.preview_busy, egui::Button::new("Назад")).clicked() { self.local_action(Work::Key(epoch, ControlKey::Back)); }
                if ui.add_enabled(!self.preview_busy, egui::Button::new("Домой")).clicked() { self.local_action(Work::Key(epoch, ControlKey::Home)); }
            });
            if let Some(frame) = self.display.as_ref() {
                let (width,height,texture) = (frame.width, frame.height, frame.texture.clone());
                ui.label(format!("{} × {} px · клик = tap, перетаскивание = один swipe", width,height));
                let available = ui.available_size();
                let scale = (available.x / width as f32).min(available.y / height as f32).min(1.0).max(0.01);
                let display_size = egui::vec2(width as f32 * scale, height as f32 * scale);
                let response = ui.add(egui::Image::new((texture.id(), display_size)).sense(egui::Sense::click_and_drag()));
                let epoch = self.privacy.epoch();
                if response.drag_started() {
                    self.drag_start = ui.input(|input| input.pointer.press_origin())
                        .or_else(|| response.interact_pointer_pos())
                        .filter(|pos| response.rect.contains(*pos))
                        .map(|pos| pixel_at(response.rect, pos,width,height));
                }
                if response.drag_stopped() {
                    let start = self.drag_start.take();
                    let end = response.interact_pointer_pos().or_else(|| ui.input(|input| input.pointer.latest_pos()))
                        .map(|pos| pixel_at(response.rect, pos,width,height));
                    if let (Some((x1,y1)), Some((x2,y2))) = (start,end) {
                        if (x1,y1) != (x2,y2) { self.local_action(Work::Swipe(epoch,x1,y1,x2,y2)); }
                    }
                } else if response.clicked() {
                    if let Some(pos) = response.interact_pointer_pos().filter(|p| response.rect.contains(*p)) {
                        let (x,y) = pixel_at(response.rect,pos,width,height);
                        self.local_action(Work::Tap(epoch,x,y));
                    }
                }
            } else { ui.label("Кадр не загружен. Снимок будет сделан только по вашему запросу."); }
        });
    }
}

fn main() -> std::process::ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [] => {}
        [arg] if arg == "--help" || arg == "-h" => {
            println!("LAP-auto native GUI — launch without arguments. --check-config: offline startup check. --version: package version.");
            return std::process::ExitCode::SUCCESS;
        }
        [arg] if arg == "--version" => {
            println!("lap-auto {}", env!("CARGO_PKG_VERSION"));
            return std::process::ExitCode::SUCCESS;
        }
        [arg] if arg == "--check-config" => {
            println!("GUI executable available; configuration is supplied interactively. No network or emulator checks performed.");
            return std::process::ExitCode::SUCCESS;
        }
        _ => { eprintln!("Unsupported command-line option."); return std::process::ExitCode::from(2); }
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1100.0, 800.0]).with_min_inner_size([750.0, 570.0]),
        ..Default::default()
    };
    match eframe::run_native("LAP-auto", options, Box::new(|_| Ok(Box::new(LapApp::new())))) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(_) => { eprintln!("Could not open the LAP-auto window."); std::process::ExitCode::FAILURE }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    #[derive(Default)]
    struct Fake(AtomicUsize);
    impl Control for Fake {
        fn status(&self)->Result<String,ControlError>{ self.0.fetch_add(1,Ordering::SeqCst); Ok("ready".into()) }
        fn screenshot(&self)->Result<Frame,ControlError>{ self.0.fetch_add(1,Ordering::SeqCst); Ok(Frame{png:vec![],width:1,height:1}) }
        fn tap(&self,_:u32,_:u32)->Result<(),ControlError>{ self.0.fetch_add(1,Ordering::SeqCst); Ok(()) }
        fn swipe(&self,_:u32,_:u32,_:u32,_:u32,_:u32)->Result<(),ControlError>{ self.0.fetch_add(1,Ordering::SeqCst); Ok(()) }
        fn key(&self,_:ControlKey)->Result<(),ControlError>{ self.0.fetch_add(1,Ordering::SeqCst); Ok(()) }
        fn start(&self)->Result<(),ControlError>{ self.0.fetch_add(1,Ordering::SeqCst); Ok(()) }
        fn stop(&self)->Result<(),ControlError>{ self.0.fetch_add(1,Ordering::SeqCst); Ok(()) }
    }
    #[test]
    fn avd_discovery_does_not_apply_results_for_another_path() {
        let mut app = LapApp::new();
        app.emulator_path = "current-sdk".into();
        app.busy = true;
        assert!(app.tx.send(Event::Avds(PathBuf::from("old-sdk"), Ok(vec!["Old_AVD".into()]))).is_ok());
        app.drain_events(&egui::Context::default());
        assert!(app.avd_choices.is_empty());
        assert!(app.avd_name.is_empty());
        assert!(app.tx.send(Event::Avds(PathBuf::from("current-sdk"), Ok(vec!["Current_AVD".into()]))).is_ok());
        app.drain_events(&egui::Context::default());
        assert_eq!(app.avd_choices, vec![String::from("Current_AVD")]);
        assert_eq!(app.avd_name, "Current_AVD");
        assert!(app.runtime.is_none());
    }
    #[test]
    fn pairing_result_never_authorizes_a_user() {
        let mut app = LapApp::new();
        app.allowed = "42".into();
        app.busy = true;
        app.pairing_stop = Some(Arc::new(AtomicBool::new(false)));
        assert!(app.tx.send(Event::PairingReady("/id 0123456789abcdef0123456789abcdef".into())).is_ok());
        assert!(app.tx.send(Event::PairingFinished(PairingOutcome::Found(12345))).is_ok());
        app.drain_events(&egui::Context::default());
        assert_eq!(app.allowed, "42");
        assert_eq!(app.pairing_id, Some(12345));
        assert!(app.pairing_command.is_none());
        assert!(app.pairing_stop.is_none());
        assert!(!app.busy);
    }
    #[test]
    fn cancelled_pairing_ignores_late_challenge_and_result() {
        let mut app = LapApp::new();
        app.allowed = "42".into();
        app.busy = true;
        app.pairing_stop = Some(Arc::new(AtomicBool::new(true)));
        assert!(app.tx.send(Event::PairingReady("/id 0123456789abcdef0123456789abcdef".into())).is_ok());
        assert!(app.tx.send(Event::PairingFinished(PairingOutcome::Found(12345))).is_ok());
        app.drain_events(&egui::Context::default());
        assert_eq!(app.allowed, "42");
        assert!(app.pairing_command.is_none());
        assert!(app.pairing_id.is_none());
        assert!(!app.busy);
    }
    #[test]
    fn all_remote_operations_are_disabled_in_private_modes() {
        let fake = Arc::new(Fake::default());
        let privacy = Arc::new(Privacy::default());
        let remote = RemoteControl { inner: fake.clone(), privacy: privacy.clone() };
        for mode in [IDLE, LOGIN, PREVIEW, TRANSITION] {
            privacy.set(mode);
            assert!(remote.screenshot().is_err()); assert!(remote.tap(0,0).is_err());
            assert!(remote.swipe(0,0,1,1,300).is_err()); assert!(remote.key(ControlKey::Home).is_err());
            assert!(remote.status().is_err()); assert!(remote.start().is_err()); assert!(remote.stop().is_err());
        }
        assert_eq!(fake.0.load(Ordering::SeqCst),0);
        privacy.set(REMOTE); assert!(remote.status().is_ok());
        assert_eq!(fake.0.load(Ordering::SeqCst),1);
    }
    #[test]
    fn preview_epoch_invalidates_queued_frames() {
        let privacy = Privacy::default();
        let old = privacy.set(PREVIEW); assert!(privacy.preview(old));
        privacy.set(LOGIN); assert!(!privacy.preview(old));
        let new = privacy.set(PREVIEW); assert!(privacy.preview(new)); assert!(!privacy.preview(old));
    }
    #[test]
    fn in_flight_remote_result_is_discarded_on_privacy_transition() {
        let fake = Arc::new(Fake::default());
        let privacy = Arc::new(Privacy::default());
        privacy.set(REMOTE);
        let remote = RemoteControl { inner: fake, privacy: privacy.clone() };
        let (entered_tx, entered_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel();
        let join = thread::spawn(move || remote.call(|_| {
            entered_tx.send(()).unwrap();
            resume_rx.recv().unwrap();
            Ok(Frame { png: vec![], width:1, height:1 })
        }));
        entered_rx.recv().unwrap();
        privacy.set(LOGIN);
        resume_tx.send(()).unwrap();
        assert!(join.join().unwrap().is_err());
    }
    #[test]
    fn original_pixel_coordinates_clamp_to_image_bounds() {
        let rect=egui::Rect::from_min_size(egui::pos2(10.0,20.0),egui::vec2(100.0,200.0));
        assert_eq!(pixel_at(rect,egui::pos2(60.0,120.0),1080,1920),(540,960));
        assert_eq!(pixel_at(rect,egui::pos2(110.0,220.0),1080,1920),(1079,1919));
        assert_eq!(pixel_at(rect,egui::pos2(-10.0,-20.0),1080,1920),(0,0));
    }
}
