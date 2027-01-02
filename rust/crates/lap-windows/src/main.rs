//! Native Windows GUI. All credentials stay in process memory. Network and
//! emulator work run off the UI thread; there is no automatic screen capture.
#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

mod design;
mod field_ui;
mod home_inspection;
mod native_file_dialog;
mod home_ui;
mod login_repaint;
mod login_ui;
mod host_budget;
mod expedition_ui;
mod world_plan_ui;
use lap_field_guide::reader::Language as GameLanguage;
mod dev_log;
mod support_ui;
use dev_log::{DevLog, DevEvent, DevClass};
use support_ui::{Detail, Incident};
mod background;
mod local_ui;
mod link_ui;
mod instance_selector;
mod multi_ui;

use design::{Icon, Tab};
use background::{BackgroundPolicy,NativeTray,TrayAction,WindowAction};
use local_ui::{LocalCommand,LocalUi};
use link_ui::LinkUi;
use multi_ui::MultiUi;
use eframe::egui;
use lap_core::{discover_user_id, parse_allowlist, run_bot_with_extension, validate_token, BotConfig, BotExtension, ExtensionHub, Control, ControlError, ControlKey, Frame, TelegramReceiverIssue};
use lap_emulator::{list_avds_in, EmulatorConfig, ManagedEmulator, VisibleGraphics, VisibleGraphicsObservation, VisibleProcessStatus, StartupDiagnostic, StartupOutput};
use lap_planner::LocalPlanner;
use lap_reminders::LocalReminders;
use lap_local::{LocalAction,LocalSaas,PlannerAction,TrackerAction,Category};
use lap_provision::{detect, provision, ProvisionConfig, ProvisionEvent, ProvisionPlan, ProvisionedRuntime};
use lap_tracker::TrackerExtension;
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

const LOGIN_HINT: &str = "Войдите в официальном окне Android, затем закройте его обычным способом. Снимки и Telegram отключены.";
const LOGIN_DONE: &str = "Окно закрыто · запустить в фоне";
const INITIAL_HINT: &str = "Начните с подготовки Android.";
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
    visible_graphics: VisibleGraphics,
    avd_root: Option<PathBuf>,
}
impl LaunchSettings {
    fn config(&self) -> EmulatorConfig {
        EmulatorConfig {
            emulator_path: self.path.clone(), avd_name: self.avd.clone(),
            grpc_port: self.grpc_port, headless: self.headless, avd_root: self.avd_root.clone(),
        }
    }
}
#[derive(Clone)]
struct RuntimeInfo {
    control: Arc<ManagedEmulator>,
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
    Reconfigure(u64, LaunchSettings, Arc<AtomicBool>),
    ListAvds(PathBuf, Option<PathBuf>),
    DetectSetup,
    Keyboard(u64, ProvisionedRuntime, login_ui::KeyboardWork),
    Provision { approved: bool, stop: Arc<AtomicBool> },
    Stop(u64),
    Status(u64),
    VisibleStatus(u64),
    WatchVisible,
    Barrier(u64),
    Refresh(u64),
    InspectGame(u64, GameLanguage, lap_field_guide::Focus),
    ReadHint(u64, Arc<ManagedEmulator>, GameLanguage, lap_field_guide::Focus),
    Tap(u64, u32, u32),
    Swipe(u64, u32, u32, u32, u32),
    Key(u64, ControlKey),
    Shutdown,
}

enum PairingOutcome { Found(i64), NoMatch, Failed(TelegramReceiverIssue) }

// Worker/UI boundary: send only fixed categories, never error strings.
fn receiver_issue(error: ControlError) -> TelegramReceiverIssue {
    error.telegram_receiver_issue().unwrap_or(TelegramReceiverIssue::Other)
}
fn pairing_outcome(result: Result<Option<i64>, ControlError>) -> PairingOutcome {
    match result {
        Ok(Some(id)) if (1..=4_503_599_627_370_495).contains(&id) => PairingOutcome::Found(id),
        Ok(None) => PairingOutcome::NoMatch,
        Ok(Some(_)) => PairingOutcome::Failed(TelegramReceiverIssue::Other),
        Err(error) => PairingOutcome::Failed(receiver_issue(error)),
    }
}

enum Event {
    Runtime(u64, Option<RuntimeInfo>, bool, Option<Detail>),
    Avds(PathBuf, Option<PathBuf>, Result<Vec<String>, ControlError>),
    SetupDetected(Result<ProvisionPlan, String>, Option<lap_provision::ManagedKeyboardState>),
    Keyboard(u64, ProvisionedRuntime, login_ui::KeyboardWork, lap_provision::ManagedKeyboardState),
    ProvisionProgress(ProvisionEvent),
    ProvisionFinished(Result<ProvisionedRuntime, String>, Option<lap_provision::ManagedKeyboardState>),
    LaunchCheckFailed(u64, String, Detail),
    StartupFeedback(u64, Incident, String),
    Status(u64, String),
    VisibleStatus(u64, Option<VisibleProcessStatus>, Option<StartupDiagnostic>),
    GraphicsObserved(u64, VisibleGraphicsObservation),
    PreviewReady(u64),
    Frame(u64, Result<PreviewPixels, ControlError>),
    GameFrame(u64, Result<(PreviewPixels,field_ui::Answer),ControlError>),
    ReadHint(u64,field_ui::Answer),
    LocalAction(u64, bool),
    BotStopped(Result<(), TelegramReceiverIssue>),
    PairingReady(String),
    PairingFinished(PairingOutcome),
    LocalResult { text:String, tracker_enabled:bool, persistent:bool },
}

fn visible_detail(observation: Option<VisibleProcessStatus>,diagnostic:Option<StartupDiagnostic>) -> Detail {
    let (class, code) = match observation {
        Some(VisibleProcessStatus::Exited { launcher_exit_code }) => (diagnostic.filter(|d|d.has_reason()).map_or(DevClass::ExitObserved,|d|support_class(d.code())), launcher_exit_code),
        Some(VisibleProcessStatus::NotRunning) => (DevClass::NoOwnedProcess, None),
        Some(VisibleProcessStatus::Running) => (DevClass::ProcessLive, None),
        None => (DevClass::Unavailable, None),
    };
    Detail(DevEvent::VisibleStatus, class, code)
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

type SharedDev = Arc<Mutex<Option<DevLog>>>;
fn report(log: &SharedDev, event: DevEvent, class: DevClass, exit: Option<i32>) {
    if let Ok(mut slot) = log.lock() {
        if let Some(writer) = slot.as_mut() {
            if !writer.record(event, class, exit) { *slot = None; }
        }
    }
}
fn support_class(code: &str) -> DevClass {
    match code {
        "emu_avd_missing" | "emu_system_image" => DevClass::ImageMissing,
        "emu_avd_busy" => DevClass::AvdLocked,
        "emu_disk_space" => DevClass::ResourceLimit,
        "emu_acceleration" => DevClass::AccelUnavailable,
        "emu_whpx_partition" => DevClass::HypervisorStartFailed,
        "emu_graphics" => DevClass::Graphics,
        "emu_dependency" | "emu_sdk_root" | "emu_unsupported_option" | "emu_preflight" => DevClass::SdkInvalid,
        "emu_spawn" => DevClass::Spawn, "emu_private_discovery" => DevClass::PrivateChannel,
        "emu_auth" => DevClass::AuthUnavailable, "emu_process_exit" => DevClass::ExitedEarly,
        _ => DevClass::Unknown,
    }
}
fn report_startup_output(log:&SharedDev,diagnostic:Option<StartupDiagnostic>){
    let Some(d)=diagnostic else{return;};
    let class=match d.output_state(){
        StartupOutput::Unavailable=>DevClass::Unavailable,StartupOutput::Empty=>DevClass::OutputEmpty,
        StartupOutput::Unclassified=>DevClass::OutputUnclassified,StartupOutput::Limited=>DevClass::OutputLimited,
        StartupOutput::Incomplete=>DevClass::OutputIncomplete,StartupOutput::Classified=>DevClass::OutputClassified,
    };
    report(log,DevEvent::StartupOutput,class,None);
}
// Only a visible, LAP-owned session needs a heartbeat. Nothing in this
// watch touches the guest or decides whether Google sign-in succeeded.
fn next_worker_command(rx: &Receiver<Work>, visible: bool, interval: Duration) -> Option<Work> {
    if !visible { return rx.recv().ok(); }
    match rx.recv_timeout(interval) {
        Ok(work) => Some(work),
        Err(mpsc::RecvTimeoutError::Timeout) => Some(Work::WatchVisible),
        Err(mpsc::RecvTimeoutError::Disconnected) => None,
    }
}

fn emulator_worker(rx: Receiver<Work>, tx: Sender<Event>, privacy: Arc<Privacy>, dev: SharedDev, gui: Option<egui::Context>) {
    run_emulator_worker(rx, tx, privacy, dev, None, Duration::from_secs(2), gui);
}

fn run_emulator_worker(rx: Receiver<Work>, tx: Sender<Event>, privacy: Arc<Privacy>, dev: SharedDev, mut runtime: Option<RuntimeInfo>, visible_interval: Duration, gui: Option<egui::Context>) {
    // Current invocation only. The positive-only typed SDK indication is not
    // guest readiness, a frame-rate benchmark, or physical GPU detection.
    let mut reported_graphics = VisibleGraphicsObservation::Unknown;
    while let Some(work) = next_worker_command(&rx, runtime.as_ref().is_some_and(|r| !r.settings.headless), visible_interval) {
        match work {
            Work::Keyboard(epoch, target, op) => {
                let state = login_ui::keyboard_work(&privacy, epoch, runtime.is_none(), &target, op);
                let _ = tx.send(Event::Keyboard(epoch, target, op, state));
            }
            Work::DetectSetup => {
                report(&dev, DevEvent::SetupDetect, DevClass::Started, None);
                let result = if runtime.is_none() && privacy.mode() == IDLE {
                    ProvisionConfig::managed().and_then(|cfg| detect(&cfg)).map_err(|error| error.to_string())
                } else { Err("Проверка доступна только при остановленной среде.".into()) };
                report(&dev, DevEvent::SetupDetect, if result.is_err() { DevClass::Failed } else if result.as_ref().is_ok_and(|p| p.existing_runtime.is_some()) { DevClass::Succeeded } else { DevClass::Unavailable }, None);
                let state = result.as_ref().ok().and_then(|p| p.existing_runtime.as_ref()).map(lap_provision::managed_keyboard_state);
                let _ = tx.send(Event::SetupDetected(result, state));
            }
            Work::Provision { approved, stop } => {
                report(&dev, DevEvent::Provision, DevClass::Started, None);
                let result = if approved && runtime.is_none() && privacy.mode() == IDLE && !stop.load(Ordering::Acquire) {
                    ProvisionConfig::managed().and_then(|mut cfg| {
                        cfg.review_licenses = true;
                        provision(&cfg, stop.as_ref(), |event| { let _ = tx.send(Event::ProvisionProgress(event)); })
                    }).map_err(|error| error.to_string())
                } else { Err("Подготовка не начата: отменена или среда занята.".into()) };
                report(&dev, DevEvent::Provision, if stop.load(Ordering::Acquire) { DevClass::Cancelled } else if result.is_ok() { DevClass::Succeeded } else { DevClass::Failed }, None);
                let state = result.as_ref().ok().map(lap_provision::managed_keyboard_state);
                let _ = tx.send(Event::ProvisionFinished(result, state));
            }
            Work::ListAvds(path, root) => {
                // The explicit local probe never touches a running Android
                // session or starts Telegram.
                let result = if runtime.is_none() && privacy.mode() == IDLE {
                    list_avds_in(&path, root.as_deref())
                } else { Err(ControlError::new("Stop the runtime before AVD discovery.")) };
                let _ = tx.send(Event::Avds(path, root, result));
            }
            Work::Reconfigure(attempt, settings, cancel) => {
                report(&dev, DevEvent::LaunchRequested, if settings.headless { DevClass::Headless } else { DevClass::Visible }, None);
                // Frontend only sends this after the Telegram worker exits. A
                // failed stop never starts another child against the same AVD.
                let Ok(_guard) = privacy.gate.lock() else {
                    let _ = tx.send(Event::Runtime(attempt, runtime.clone(), false, None));
                    continue;
                };
                if privacy.mode() != TRANSITION || cancel.load(Ordering::Acquire) {
                    let detail=Detail(DevEvent::LaunchFinished,DevClass::Cancelled,None);
                    report(&dev,detail.0,detail.1,detail.2);
                    let _ = tx.send(Event::Runtime(attempt, runtime.clone(), false, Some(detail)));
                    continue;
                }
                if let Some(old) = runtime.as_mut() {
                    report(&dev, DevEvent::StopRequested, DevClass::Started, None);
                    if old.control.stop().is_err() {
                        let detail=Detail(DevEvent::StopFinished,DevClass::Failed,None);
                        report(&dev,detail.0,detail.1,detail.2);
                        let closing_visible = !old.settings.headless;
                        old.ready = false;
                        let _ = tx.send(Event::Runtime(attempt, runtime.clone(), false, Some(detail)));
                        let hint=if closing_visible { "Сначала закройте само окно Android обычным способом. После его закрытия повторите запуск скрытого сеанса. LAP-auto не будет принудительно закрывать окно входа." }
                            else { "Остановка предыдущего скрытого сеанса не подтверждена. Второй экземпляр не запущен. Проверьте состояние и повторите после остановки." };
                        let _ = tx.send(Event::StartupFeedback(attempt, Incident::StopUnconfirmed, hint.into()));
                        continue;
                    }
                    report(&dev, DevEvent::StopFinished, DevClass::Succeeded, None);
                }
                runtime = None;
                reported_graphics = VisibleGraphicsObservation::Unknown;
                match ManagedEmulator::new(settings.config()) {
                    Ok(emulator) => {
                        let emulator = emulator.with_visible_graphics(settings.visible_graphics);
                        // Detection at startup only lists SDK/AVD files. Probe the official
                        // emulator's accelerator only after an explicit launch request.
                        #[cfg(windows)]
                        {
                            let candidate = ProvisionedRuntime {
                                emulator_path: settings.path.clone(),
                                avd_name: settings.avd.clone(),
                                avd_root: settings.avd_root.clone(),
                            };
                            report(&dev,DevEvent::SdkPrerequisite,DevClass::Started,None);
                            if let Err(error)=lap_provision::check_runtime_sdk_dependency(&candidate){
                                let detail=Detail(DevEvent::SdkPrerequisite,DevClass::SdkInvalid,None);
                                report(&dev,detail.0,detail.1,detail.2);
                                let _=tx.send(Event::LaunchCheckFailed(attempt,error.to_string(),detail));continue;
                            }
                            report(&dev,DevEvent::SdkPrerequisite,DevClass::Succeeded,None);
                            report(&dev, DevEvent::AccelerationCheck, DevClass::Started, None);
                            if let Err(error) = lap_provision::check_runtime_acceleration(&candidate, &cancel) {
                                let detail=Detail(DevEvent::AccelerationCheck,if cancel.load(Ordering::Acquire) { DevClass::Cancelled } else { DevClass::Failed },None);
                                report(&dev,detail.0,detail.1,detail.2);
                                let _ = tx.send(Event::LaunchCheckFailed(attempt,error.to_string(),detail));
                                continue;
                            }
                            report(&dev, DevEvent::AccelerationCheck, DevClass::Succeeded, None);
                        }
                        if cancel.load(Ordering::Acquire) || privacy.mode() != TRANSITION {
                            let detail=Detail(DevEvent::LaunchFinished,DevClass::Cancelled,None);
                            report(&dev,detail.0,detail.1,detail.2);
                            let _ = tx.send(Event::Runtime(attempt,None,false,Some(detail)));
                            continue;
                        }
                        if !settings.headless {
                            // A requested policy, not a measured GPU, frame rate or keyboard event.
                            report(&dev, DevEvent::VisibleGraphicsRequested, login_ui::requested_class(settings.visible_graphics), None);
                        }
                        let ctl=Arc::new(emulator);
                        if ctl.start().is_ok() {
                            let detail=Detail(DevEvent::LaunchFinished,if settings.headless { DevClass::Succeeded } else { DevClass::ProcessLive },None);
                            report(&dev,detail.0,detail.1,detail.2);
                            runtime = Some(RuntimeInfo { control: ctl, settings, ready: true });
                            let _ = tx.send(Event::Runtime(attempt,runtime.clone(),true,Some(detail)));
                        } else {
                            // If cleanup is uncertain, keep a handle but don't
                            // enable Telegram, preview, or a duplicate launch.
                            let diagnostic=ctl.startup_diagnostic();
                            let incident=if settings.headless { Incident::AndroidLaunch } else { Incident::GoogleLoginLaunch };
                            let reason=diagnostic.map_or_else(|| "Android не подтвердил запуск. Откройте локальный журнал.".to_owned(),
                                |d| format!("{} [{}]",d.message(),d.code()));
                            let detail=Detail(DevEvent::LaunchFinished,diagnostic.map_or(DevClass::Unknown,|d|support_class(d.code())),diagnostic.and_then(|d|d.exit_code()));
                            report(&dev,detail.0,detail.1,detail.2);
                            report_startup_output(&dev,diagnostic);
                            if ctl.stop().is_err() {
                                runtime = Some(RuntimeInfo { control: ctl, settings, ready: false });
                            }
                            let _ = tx.send(Event::Runtime(attempt,runtime.clone(),false,Some(detail)));
                            let _ = tx.send(Event::StartupFeedback(attempt, incident, reason));
                        }
                    }
                    Err(_) => { let detail=Detail(DevEvent::LaunchFinished,DevClass::SdkInvalid,None); report(&dev,detail.0,detail.1,detail.2); let _ = tx.send(Event::Runtime(attempt,None,false,Some(detail))); let _ = tx.send(Event::StartupFeedback(attempt, Incident::SdkSetup,"Проверьте выбранный путь SDK и имя AVD.".into())); }
                }
            }
            Work::Stop(attempt) => {
                report(&dev, DevEvent::StopRequested, DevClass::Started, None);
                let Ok(_guard) = privacy.gate.lock() else {
                    let _ = tx.send(Event::Runtime(attempt, runtime.clone(), false, None));
                    continue;
                };
                let ok = runtime.as_ref().map_or(true, |r| r.control.stop().is_ok());
                let detail=Detail(DevEvent::StopFinished,if ok { DevClass::Succeeded } else { DevClass::Failed },None);
                report(&dev,detail.0,detail.1,detail.2);
                if ok { runtime = None; } else if let Some(r) = runtime.as_mut() { r.ready = false; }
                let _ = tx.send(Event::Runtime(attempt,runtime.clone(),ok,Some(detail)));
            }
            Work::VisibleStatus(_) | Work::WatchVisible => {
                let (epoch, automatic) = match work {
                    Work::VisibleStatus(epoch) => (epoch, false),
                    _ => (privacy.epoch(), true),
                };
                let Ok(_guard) = privacy.gate.lock() else {
                    if !automatic { let _ = tx.send(Event::VisibleStatus(epoch, None, None)); }
                    continue;
                };
                if privacy.epoch() != epoch || privacy.mode() != LOGIN { continue; }
                let observation = match &runtime {
                    Some(r) if !r.settings.headless => r.control.visible_process_status().ok(),
                    None => Some(VisibleProcessStatus::NotRunning),
                    Some(_) => None,
                };
                if let Some(r) = runtime.as_ref().filter(|r| !r.settings.headless) {
                    let graphics = r.control.visible_graphics_observation();
                    let changed = graphics != VisibleGraphicsObservation::Unknown && graphics != reported_graphics;
                    if changed {
                        report(&dev, DevEvent::VisibleGraphicsObserved, DevClass::SoftwareAdapterReported, None);
                        reported_graphics = graphics;
                    }
                    // Restore earlier evidence after a manual status request
                    // (e.g. following a stop attempt not confirmed). Unknown
                    // never overwrites positive evidence for this invocation.
                    if changed || !automatic {
                        if tx.send(Event::GraphicsObserved(epoch, reported_graphics)).is_ok() {
                            if let Some(ctx) = &gui { ctx.request_repaint(); }
                        }
                    }
                }
                // A running process is not proof of a window or login. Quiet
                // heartbeats must not replace the UI hint or fill the dev log.
                if automatic && matches!(observation, None | Some(VisibleProcessStatus::Running)) { continue; }
                let diagnostic=if matches!(observation,Some(VisibleProcessStatus::Exited{..})){runtime.as_ref().and_then(|r|r.control.startup_diagnostic())}else{None};
                let detail=visible_detail(observation,diagnostic);
                report(&dev,detail.0,detail.1,detail.2);
                report_startup_output(&dev,diagnostic);
                if matches!(observation, Some(VisibleProcessStatus::Exited { .. } | VisibleProcessStatus::NotRunning)) {
                    runtime = None;
                }
                let sent = tx.send(Event::VisibleStatus(epoch, observation, diagnostic)).is_ok();
                drop(_guard);
                // The companion window can be asleep while the SDK owns keyboard focus.
                // Publish first, then wake it on a real status change (never on quiet heartbeats).
                if sent {
                    if let Some(ctx) = &gui { ctx.request_repaint(); }
                }
            }
            Work::Status(epoch) => {
                let status = match privacy.gate.lock() {
                    Ok(_guard) if privacy.epoch()==epoch && matches!(privacy.mode(), IDLE | PREVIEW | REMOTE) => runtime.as_ref().filter(|r| r.settings.headless).map_or_else(
                        || "Фоновый сеанс Android не запущен через LAP-auto.".to_owned(),
                        |r| match r.control.status().ok().as_deref() {
                            Some("ready") => "Android подтвердил загрузку при проверке. Вход в Google и доступ к игре не проверены.",
                            Some("booting") => "Локальный канал ответил. Android ещё загружается.",
                            Some("stopped") => "Фоновый процесс остановлен. Остановите сеанс в LAP перед новым запуском.",
                            _ => "Не удалось подтвердить состояние фонового Android.",
                        }.to_owned(),
                    ),
                    _ => "Проверка состояния недоступна.".to_owned(),
                };
                if tx.send(Event::Status(epoch, status)).is_ok() {
                    if let Some(ctx) = &gui { ctx.request_repaint(); }
                }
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
            Work::ReadHint(epoch,target,lang,focus) => {
                let answer=home_inspection::read_hint(runtime.as_ref(),&target,&privacy,epoch,lang,focus);
                if privacy.mode()==home_inspection::READ_HINT && privacy.epoch()==epoch {
                    let _=tx.send(Event::ReadHint(epoch,answer));
                }
            }
            Work::InspectGame(epoch,lang,focus) => {
                let result = local_call(&runtime,&privacy,epoch,|c|c.screenshot()).and_then(PreviewPixels::decode)
                    .map(|px| {
                        let found=if privacy.preview(epoch) {lap_field_guide::reader::default_provider(lang)
                            .and_then(|p|lap_field_guide::reader::read_focused_while(px.width,px.height,&px.rgba,&p,focus,||privacy.preview(epoch)))}
                            else{Err("Локальная сессия закрыта.")};
                        (px,found)
                    });
                if privacy.preview(epoch){let _=tx.send(Event::GameFrame(epoch,result));}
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
    let stopped = runtime.take().is_none_or(|r| privacy.gate.lock().is_ok_and(|_guard|r.control.stop().is_ok()));
    report(&dev, DevEvent::WorkerExit, if stopped {DevClass::Succeeded} else {DevClass::Failed}, None);
}

enum LocalWork { Command(LocalCommand), Shutdown }
fn local_worker(rx:Receiver<LocalWork>, tx:Sender<Event>, session:Arc<LocalSaas>) {
    while let Ok(work)=rx.recv() {
        let result=match work {
            LocalWork::Shutdown=>break,
            LocalWork::Command(LocalCommand::Execute(action))=>session.execute(action),
            LocalWork::Command(LocalCommand::SetTracker(key))=>session.set_tracker_key(key.as_deref()).map(|_|{
                if session.tracker_enabled(){"Tracker включён локально. Запросы выполняются только по вашим кнопкам.".into()}else{"Локальный Tracker выключен.".into()}
            }),
        };
        let text=match result {
            Ok(text)=>text.chars().filter(|c|!c.is_control()||*c=='\n').take(4300).collect(),
            Err(error)=>format!("Ошибка: {}",safe_status(error.message().to_owned())),
        };
        let _=tx.send(Event::LocalResult{text,tracker_enabled:session.tracker_enabled(),persistent:session.is_persistent()});
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SetupState { Unknown, Checking, NeedInstall, Installing, Ready, Failed }

#[derive(PartialEq, Eq)]
enum BotState { Stopped, Running, Stopping }
enum Pending { Configure(LaunchSettings), Stop, Preview }
struct DisplayFrame { texture: egui::TextureHandle, width: u32, height: u32 }

struct LapApp {
    tab: Tab,
    setup_open: bool,
    next_visible_graphics: VisibleGraphics,
    observed_graphics: VisibleGraphicsObservation,
    keyboard: login_ui::KeyboardUi,
    host_budget: host_budget::HostBudgetUi,
    last_launch_headless: Option<bool>,
    telegram_open: bool,
    advanced_open: bool,
    multi_view:bool,
    multi:MultiUi,
    local_ui: LocalUi,
    guide:field_ui::Guide,
    home_inspector:home_inspection::HomeInspector,
    local_session: Option<Arc<LocalSaas>>,
    link_ui: LinkUi,
    local_worker: Option<Sender<LocalWork>>,
    local_join: Option<JoinHandle<()>>,
    background: BackgroundPolicy,
    tray: Option<NativeTray>,
    dev: SharedDev,
    incident: Incident,
    attempt: u64,
    detail: Option<Detail>,
    support_feedback: support_ui::Feedback,
    stop_requested: bool,
    launch_cancel: Option<Arc<AtomicBool>>,
    setup: SetupState,
    setup_message: String,
    setup_stage: String,
    java_found: bool,
    license_review: bool,
    provision_stop: Option<Arc<AtomicBool>>,
    avd_root: Option<PathBuf>,
    emulator_path: String,
    avd_name: String,
    avd_choices: Vec<String>,
    require_manual_avd_choice: bool,
    grpc_port: String,
    token: String,
    allowed: String,
    tracker_enabled: bool,
    tracker_key: String,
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
    telegram_issue: Option<TelegramReceiverIssue>,
    pairing_id: Option<i64>,
    planner: Arc<LocalPlanner>,
    remote_reminders: Arc<LocalReminders>,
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
    fn new() -> Self { Self::with_dev_log(None, None) }
    fn with_dev_log(log: Option<DevLog>, gui: Option<egui::Context>) -> Self {
        let dev = Arc::new(Mutex::new(log));
        report(&dev, DevEvent::AppStart, DevClass::Started, None);
        let worker_log = dev.clone();
        let privacy = Arc::new(Privacy::default());
        let (worker, work_rx) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        let worker_tx = tx.clone();
        let worker_privacy = Arc::clone(&privacy);
        let join = thread::spawn(move || emulator_worker(work_rx, worker_tx, worker_privacy, worker_log, gui));
        let mut local_ui=LocalUi::default();
        let (local_session,local_worker,local_join)=match LocalSaas::new(1) {
            Ok(session)=>{
                local_ui.ready=true;local_ui.persistent=session.is_persistent();
                let (local_tx,local_rx)=mpsc::channel();let event_tx=tx.clone();
                let session=Arc::new(session);let worker_session=session.clone();
                let join=thread::spawn(move||local_worker(local_rx,event_tx,worker_session));
                (Some(session),Some(local_tx),Some(join))
            }
            Err(_)=>{local_ui.result="Ошибка: локальные инструменты не инициализированы.".into();(None,None,None)}
        };
        Self {
            dev, incident: Incident::default(), attempt: 0, detail: None, support_feedback: support_ui::Feedback::default(),
            home_inspector:Default::default(),guide:Default::default(),setup_open: false,keyboard:Default::default(),host_budget:Default::default(),next_visible_graphics:VisibleGraphics::Auto,observed_graphics:VisibleGraphicsObservation::Unknown,last_launch_headless:None,telegram_open:false,advanced_open:false,
            tab: Tab::Overview, multi_view:false,multi:MultiUi::new(multi_ui::production_builder()),local_ui, local_session, link_ui:LinkUi::default(), local_worker, local_join, background:BackgroundPolicy::default(),tray:None,stop_requested:false,launch_cancel:None, setup: SetupState::Unknown,
            setup_message: "Проверьте установленный Android SDK или подготовьте управляемую среду.".into(),
            setup_stage: String::new(), java_found: false, license_review: false,
            provision_stop: None, avd_root: None,
            emulator_path: default_emulator_path(), avd_name: String::new(), avd_choices: Vec::new(), require_manual_avd_choice: false, grpc_port: "0".into(),
            token: String::new(), allowed: String::new(), tracker_enabled: false, tracker_key: String::new(), runtime: None, privacy, worker,
            worker_join: Some(join), rx, tx, bot_state: BotState::Stopped, bot_stop: None,
            pairing_stop: None, pairing_command: None, pairing_id: None, telegram_issue: None,
            planner: Arc::new(LocalPlanner::default()), remote_reminders: Arc::new(LocalReminders::new()), pending: None, busy: false, preview_busy: false, display: None, drag_start: None,
            status: INITIAL_HINT.into(),
        }
    }
    /// Invalidate only the current frame within one private preview session.
    /// The chosen recognizer, language, and unsaved planner inputs still apply.
    fn discard_frame(&mut self) {
        self.display = None;
        self.drag_start = None;
        self.guide.result = None;
    }
    /// Close/transition: discard the entire guide, including private inputs.
    fn clear_preview(&mut self) {
        self.discard_frame();
        self.guide.reset();
        self.preview_busy = false;
    }
    fn post(&mut self, work: Work) -> bool {
        if self.worker.send(work).is_err() {
            self.busy = false;
            self.privacy.set(IDLE);
            self.clear_preview();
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
        self.post(Work::ListAvds(path,self.avd_root.clone()));
    }
    fn begin_attempt(&mut self) {
        self.host_budget.hide();
        self.attempt = self.attempt.wrapping_add(1);
        self.observed_graphics = VisibleGraphicsObservation::Unknown;
        self.incident = Incident::NoIncident;
        self.detail = None;
        self.support_feedback = Default::default();
    }
    fn detect_setup(&mut self) {
        if self.multi.blocks_single()||self.runtime.is_some() || self.busy || self.bot_state != BotState::Stopped || self.privacy.mode() != IDLE { return; }
        self.begin_attempt();
        self.setup = SetupState::Checking;
        self.setup_message = "Проверяем имеющийся SDK, AVD и Java на компьютере…".into();
        self.busy = true;
        if !self.post(Work::DetectSetup) { self.setup = SetupState::Failed; }
    }
    fn start_provision(&mut self) {
        if self.multi.blocks_single()||!self.license_review || self.runtime.is_some() || self.busy || self.bot_state != BotState::Stopped || self.privacy.mode() != IDLE
            || self.provision_stop.is_some() || !matches!(self.setup, SetupState::NeedInstall | SetupState::Failed) { return; }
        let stop = Arc::new(AtomicBool::new(false));
        self.provision_stop = Some(stop.clone());
        self.begin_attempt();
        self.setup = SetupState::Installing;
        self.setup_stage = "Подготовка".into();
        self.setup_message = "Запускаем подготовку официального Android SDK. При запросе лицензий проверьте и подтвердите их в официальной консоли.".into();
        self.busy = true;
        if !self.post(Work::Provision { approved: true, stop }) {
            self.provision_stop = None; self.setup = SetupState::Failed;
        }
    }
    fn cancel_provision(&mut self) {
        if let Some(stop)=&self.provision_stop {
            stop.store(true, Ordering::SeqCst);
            self.setup_message = "Отмена запрошена; ждём завершения операции SDK…".into();
        }
    }
    fn accept_provisioned_runtime(&mut self, runtime: ProvisionedRuntime, state: Option<lap_provision::ManagedKeyboardState>) {
        self.keyboard = Default::default();
        // OS-wide/external AVDs are never candidates for an app-managed edit.
        if let Some(state) = state {
            self.keyboard.select(&runtime, state);
        } else if runtime.avd_root.is_some() {
            self.post(Work::Keyboard(self.privacy.epoch(), runtime.clone(), login_ui::KeyboardWork::Inspect));
        }
        self.emulator_path = runtime.emulator_path.to_string_lossy().into_owned();
        self.avd_name = runtime.avd_name;
        self.avd_root = runtime.avd_root;
        self.avd_choices.clear();
        self.grpc_port = "0".into();
        self.setup = SetupState::Ready;
        self.last_launch_headless=None;
        self.setup_message = "Android SDK и AVD найдены. Ускорение проверится при запуске.".into();
        self.license_review = false;
    }
    fn launch_settings(&self, headless: bool) -> Option<LaunchSettings> {
        if self.multi.blocks_single(){return None;}
        if let Some(runtime) = &self.runtime {
            let mut settings = runtime.settings.clone();
            settings.headless = headless;
            settings.visible_graphics = if headless { VisibleGraphics::Auto } else { self.next_visible_graphics };
            return Some(settings);
        }
        let path = self.emulator_path.trim();
        let avd = self.avd_name.trim();
        let grpc_port = self.grpc_port.trim().parse::<u16>().ok()?;
        if path.is_empty() || avd.is_empty() { return None; }
        Some(LaunchSettings { path: PathBuf::from(path), avd: avd.into(), grpc_port, headless, visible_graphics: if headless { VisibleGraphics::Auto } else { self.next_visible_graphics }, avd_root: self.avd_root.clone() })
    }
    fn transition(&mut self, pending: Pending) {
        if matches!(pending, Pending::Configure(_) | Pending::Stop) { self.begin_attempt(); }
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
                let cancel = Arc::new(AtomicBool::new(false));
                self.launch_cancel = Some(cancel.clone());
                self.post(Work::Reconfigure(self.attempt, settings, cancel));
            }
            Pending::Stop => { self.status = "Остановка эмулятора…".into(); self.post(Work::Stop(self.attempt)); }
            Pending::Preview => {
                self.status = "Подготовка локального просмотра…".into();
                self.post(Work::Barrier(self.privacy.epoch()));
            }
        }
    }
    fn stop_bot_flag(&mut self) {
        if let Some(stop) = &self.bot_stop { stop.store(true, Ordering::SeqCst); }
        self.link_ui.end(self.local_session.as_deref());
        if self.bot_state != BotState::Stopped { self.bot_state = BotState::Stopping; }
    }
    fn start_bot(&mut self) {
        if self.multi.blocks_single(){return;}
        if self.bot_state != BotState::Stopped || self.busy || self.privacy.mode() != IDLE { return; }
        let Some(runtime) = self.runtime.as_ref().filter(|r| r.ready && r.settings.headless) else { return; };
        self.telegram_issue = None;
        if validate_token(self.token.trim()).is_err() {
            self.status = "Укажите действительный токен отдельного Telegram-бота; токен не сохраняется.".into();
            return;
        }
        let Ok(ids) = parse_allowlist(self.allowed.trim()) else {
            self.status = "Укажите разрешённые числовые Telegram ID.".into(); return;
        };
        if ids.is_empty() { self.status = "Список разрешённых ID не может быть пуст.".into(); return; }
        let tracker = if self.tracker_enabled {
            match TrackerExtension::new(self.tracker_key.trim()) {
                Ok(tracker) => tracker,
                Err(_) => { self.status = "Неверная локальная настройка ключа стороннего Tracker. Отключите его или исправьте ключ.".into(); return; }
            }
        } else { TrackerExtension::disabled() };
        let link=self.link_ui.begin(self.local_session.as_deref(),ids.clone());
        let config = BotConfig { token: self.token.trim().into(), allowed_user_ids: ids };
        let control: Arc<dyn Control> = Arc::new(RemoteControl { inner: runtime.control.clone(), privacy: Arc::clone(&self.privacy) });
        let stop = Arc::new(AtomicBool::new(false));
        self.bot_stop = Some(Arc::clone(&stop));
        self.bot_state = BotState::Running;
        let epoch=self.privacy.set(REMOTE);
        self.status = "Запущен поток Telegram; фактическое соединение проверяется фоновым опросом.".into();
        let tx = self.tx.clone();
        let mut modules: Vec<Arc<dyn BotExtension>> = vec![Arc::new(lap_field_guide::telegram::ResourceTools),self.planner.clone(), self.remote_reminders.clone(), Arc::new(tracker)];
        let capture=control.clone();
        let p1=self.privacy.clone();let p2=p1.clone();let stop1=stop.clone();let stop2=stop.clone();
        if let Some(module)=lap_field_guide::telegram::InspectGame::new(&config.allowed_user_ids,
            move||capture.screenshot().ok(),
            move||!stop1.load(Ordering::Acquire)&&p1.mode()==REMOTE&&p1.epoch()==epoch,
            move|send:&mut dyn FnMut()|{if let Ok(_lock)=p2.gate.lock(){if !stop2.load(Ordering::Acquire)&&p2.mode()==REMOTE&&p2.epoch()==epoch{send();}}}){
            modules.push(Arc::new(module));
        }
        if let Some(router)=&link{modules.push(router.clone());}
        let extensions = Arc::new(ExtensionHub::new(modules));
        thread::spawn(move || {
            let result = run_bot_with_extension(config, control, stop, extensions).map_err(receiver_issue);
            // Revoke on worker failure/exit even while the GUI is hidden.
            if let Some(router)=link{let _=router.close_session();}
            let _ = tx.send(Event::BotStopped(result));
        });
    }
    fn start_pairing(&mut self) {
        if self.multi.blocks_single(){return;}
        if self.bot_state != BotState::Stopped || self.busy || self.privacy.mode() != IDLE
            || self.pairing_stop.is_some() { return; }
        self.telegram_issue = None;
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
            let _ = tx.send(Event::PairingFinished(pairing_outcome(result)));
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
    fn dispatch_local(&mut self,command:LocalCommand){
        if self.local_ui.busy||!self.local_ui.ready||self.background.exiting{return;}
        if let Some(worker)=&self.local_worker {
            if worker.send(LocalWork::Command(command)).is_ok(){self.local_ui.busy=true;}
            else{self.local_ui.ready=false;self.local_ui.result="Ошибка: локальный рабочий поток недоступен.".into();}
        }
    }
    fn set_keep_running(&mut self,enabled:bool,ctx:&egui::Context){
        self.background.keep_running=enabled;
        if enabled {
            if self.tray.is_none(){self.tray=NativeTray::new(ctx);}
            self.status=if self.tray.is_some(){"Фоновый режим включён; закрытие окна сворачивает в трей."}else{"Фоновый режим включён; при недоступном трее закрытие сворачивает на панель задач."}.into();
        }else{
            self.tray=None;self.status="Фоновый режим выключен; закрытие окна завершит приложение.".into();
        }
    }
    fn apply_window_action(&mut self,action:WindowAction,ctx:&egui::Context){
        if matches!(action,WindowAction::HideToTray|WindowAction::Minimize|WindowAction::Exit){
            self.close_home_inspection();
            self.local_ui.suspend_lab();
            if self.privacy.mode()==PREVIEW{self.close_preview();}
            self.multi.close_preview();
            self.cancel_pairing();
        }
        match action{
            WindowAction::HideToTray=>{ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));}
            WindowAction::Minimize=>{ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));}
            WindowAction::Restore=>{
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
            WindowAction::Exit=>{
                self.privacy.set(IDLE);self.stop_bot_flag();self.clear_preview();self.cancel_provision();self.multi.stop_all();
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
    fn cancel_launch(&mut self) {
        if let Some(flag) = self.launch_cancel.take() { flag.store(true, Ordering::Release); }
    }
    fn request_stop_all(&mut self){
        self.cancel_launch();
        self.multi.stop_all();
        self.cancel_pairing();self.cancel_provision();
        if self.privacy.mode()==PREVIEW{self.close_preview();}
        self.stop_requested=true;
        self.stop_bot_flag();
        if self.pending.is_some(){self.pending=Some(Pending::Stop);self.stop_requested=false;}
        self.finish_deferred_stop();
    }
    fn finish_deferred_stop(&mut self){
        if !self.stop_requested||self.busy{return;}
        if self.runtime.is_some(){self.stop_requested=false;self.transition(Pending::Stop);}
        else if self.bot_state!=BotState::Stopped{self.privacy.set(IDLE);self.stop_bot_flag();}
        else{self.stop_requested=false;self.status=if self.multi.blocks_single(){"Одиночный Android и Telegram остановлены. Состояние группы проверьте на вкладке Android."}else{"Android и Telegram остановлены."}.into();}
    }
    fn process_window_events(&mut self,ctx:&egui::Context){
        while let Some(action)=self.tray.as_ref().and_then(|tray|tray.poll()){
            match action{
                TrayAction::Open=>{let action=self.background.restore();self.apply_window_action(action,ctx);}
                TrayAction::Stop=>self.request_stop_all(),
                TrayAction::Exit=>{let action=self.background.exit();self.apply_window_action(action,ctx);}
            }
        }
        if ctx.input(|i|i.viewport().close_requested())&&!self.background.exiting{
            let action=self.background.close_requested(self.tray.is_some());
            if action!=WindowAction::Exit{ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);}
            self.apply_window_action(action,ctx);
        }
        if let Some(tray)=self.tray.as_mut(){
            let android=if self.multi.owns_registry(){"Группа AVD"}else if self.runtime.is_some(){"AVD-сеанс"}else{"Android остановлен"};
            let telegram=if self.multi.telegram_pending_or_running(){"TG группа / переход"}else{match self.bot_state{BotState::Stopped=>"TG выкл",BotState::Running=>"TG поток",BotState::Stopping=>"TG остановка"}};
            tray.update_status(&format!("LAP-auto · {android} · {telegram}"));
        }
    }
    fn drain_events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                Event::Runtime(attempt,runtime,ok,detail) if attempt == self.attempt => {
                    self.detail = detail;
                    self.busy = false; self.clear_preview(); self.runtime = runtime;
                    self.incident=if ok { Incident::NoIncident } else if self.runtime.is_some() { Incident::StopUnconfirmed } else { Incident::Unknown }; self.support_feedback=Default::default();
                    let visible = self.runtime.as_ref().is_some_and(|r| !r.settings.headless);
                    self.privacy.set(if visible { LOGIN } else { IDLE });
                    self.status = if !ok {
                        "Операция эмулятора не подтверждена. Проверьте SDK/AVD и состояние; Telegram выключен."
                    } else if visible {
                        "Процесс Android запущен. Дождитесь официального окна для входа в Google. Загрузка и вход не проверены."
                    } else if self.runtime.is_some() {
                        "Защищённый локальный канал подключён. Загрузка Android ещё не проверена."
                    } else { "Эмулятор остановлен." }.into();
                }
                Event::StartupFeedback(attempt,incident,reason) if attempt == self.attempt => {
                    self.incident=incident; self.support_feedback=Default::default(); self.status=safe_status(reason);
                }
                Event::LaunchCheckFailed(attempt,reason,detail) if attempt == self.attempt => {
                    self.detail = Some(detail);
                    self.incident=Incident::SdkSetup; self.support_feedback=Default::default();
                    self.busy = false;
                    self.clear_preview();
                    self.runtime = None;
                    self.privacy.set(IDLE);
                    self.status = format!("Android не запущен. {}", safe_status(reason));
                    self.setup_message = self.status.clone();
                    // A missing prerequisite will not reappear by retrying the
                    // same launch. Re-detect first; downloads still need consent.
                    if detail.0 == DevEvent::SdkPrerequisite { self.setup = SetupState::Failed; }
                }
                Event::Keyboard(epoch, target, op, state) => self.receive_keyboard(epoch, target, op, state),
                Event::SetupDetected(result, state) => {
                    self.busy = false;
                    match result {
                        Ok(plan) => {
                            self.java_found = plan.java_home.is_some();
                            if let Some(runtime) = plan.existing_runtime { self.accept_provisioned_runtime(runtime, state); }
                            else {
                                self.setup = SetupState::NeedInstall;
                                self.setup_message = if plan.managed_platform_tools_missing { "Существующий AVD найден; в управляемом SDK не хватает обязательного пакета Platform-Tools. Подготовьте SDK после подтверждения лицензии. Установщик сохранит существующий образ и данные AVD; команды ADB не используются." }
                                    else if plan.managed_runtime_needs_repair { "Профиль LAP_Auto сохранён, но для запуска не хватает компонентов SDK. Нажмите «Подготовить Android», чтобы восстановить среду без замены профиля." }
                                    else if self.java_found { "Готовый AVD не найден. Можно подготовить управляемую среду Android." }
                                    else { "Готовый AVD и Java 17+ не найдены. Установщик подготовит приложение с официальным Corretto OpenJDK 17 локально при необходимости." }.into();
                            }
                        }
                        Err(reason) => {
                            self.setup = SetupState::Failed;
                            self.incident=Incident::SdkSetup;
                            self.setup_message = format!("Не удалось проверить Android: {}", safe_status(reason));
                        }
                    }
                }
                Event::ProvisionProgress(event) => {
                    if self.provision_stop.as_ref().is_some_and(|stop| !stop.load(Ordering::Acquire)) {
                        self.setup_stage = safe_status(event.stage.to_owned());
                        self.setup_message = safe_status(event.message);
                    }
                }
                Event::ProvisionFinished(result, state) => {
                    let cancelled = self.provision_stop.take().is_some_and(|stop| stop.load(Ordering::Acquire));
                    self.busy = false;
                    if cancelled {
                        self.setup = SetupState::Unknown;
                        self.setup_message = "Установка остановлена или достигла завершения до отмены. Повторите проверку, чтобы узнать фактическое состояние.".into();
                    } else {
                        match result {
                            Ok(runtime) => self.accept_provisioned_runtime(runtime, state),
                            Err(reason) => {
                                self.setup = SetupState::Failed;
                                self.incident=Incident::SdkSetup;
                                self.setup_message = format!("Подготовка остановлена: {}", safe_status(reason));
                            }
                        }
                    }
                }
                Event::Avds(path, root, result) => {
                    self.busy = false;
                    if path != PathBuf::from(self.emulator_path.trim()) || root != self.avd_root {
                        self.avd_choices.clear();
                        self.status = "Путь SDK изменён. Обновите список AVD.".into();
                        continue;
                    }
                    match result {
                        Ok(names) => {
                            let old = self.avd_name.trim();
                            let missing = !old.is_empty() && !names.iter().any(|name| name == old);
                            self.avd_choices = names;
                            if missing {
                                // A successful refresh disproves the old selection.
                                // Do not silently substitute even a sole remaining guest.
                                self.avd_name.clear();
                                self.manual_binding_changed();
                            } else if !self.require_manual_avd_choice && self.avd_choices.len() == 1 && old.is_empty() {
                                self.avd_name = self.avd_choices[0].clone();
                            }
                            self.status = if self.avd_choices.is_empty() {
                                "Существующие AVD не найдены. Создайте устройство в Android Studio → Device Manager.".into()
                            } else if missing {
                                "Прежнего AVD больше нет в списке. Выберите нужный профиль перед запуском.".into()
                            } else {
                                format!("Найдено AVD: {}. Проверьте выбор перед запуском.", self.avd_choices.len())
                            };
                        }
                        Err(_) => {
                            self.avd_choices.clear();
                            self.status = "Не удалось получить список AVD. Проверьте путь к официальному SDK; при необходимости укажите имя вручную.".into();
                        }
                    }
                }
                Event::GraphicsObserved(epoch, observation) if self.privacy.epoch()==epoch
                    && self.privacy.mode()==LOGIN && self.runtime.as_ref().is_some_and(|r|!r.settings.headless) => {
                    // Unknown is lack of a new positive diagnostic, never
                    // evidence that the hardware renderer is active.
                    if observation != VisibleGraphicsObservation::Unknown {
                        self.observed_graphics = observation;
                    }
                }
                Event::VisibleStatus(epoch, observed, diagnostic) => {
                    // A late reply must not erase a replacement session or private inputs.
                    if self.privacy.epoch() != epoch || self.privacy.mode() != LOGIN { continue; }
                    self.detail = Some(visible_detail(observed,diagnostic));
                    match observed {
                        Some(VisibleProcessStatus::Running) => {
                            self.status = "Процесс Android работает. Появление окна, загрузка Android и вход в Google не проверены.".into();
                        }
                        None => self.status = "Не удалось проверить процесс Android. Сеанс не изменён.".into(),
                        Some(result) => {
                            self.host_budget.hide();
                            self.runtime = None;
                            self.clear_preview();
                            self.privacy.set(IDLE);
                            if self.avd_root.is_some() && self.setup == SetupState::Ready {
                                let target = ProvisionedRuntime { emulator_path: PathBuf::from(self.emulator_path.trim()),
                                    avd_name: self.avd_name.clone(), avd_root: self.avd_root.clone() };
                                self.post(Work::Keyboard(self.privacy.epoch(), target, login_ui::KeyboardWork::Inspect));
                            }
                            self.setup_open = true;
                            self.incident = Incident::NoIncident;
                            self.support_feedback = Default::default();
                            self.status = if let VisibleProcessStatus::Exited { launcher_exit_code } = result {
                                self.incident = Incident::VisibleSessionEnded;
                                let code = launcher_exit_code.map(|n|format!(" Код процесса запуска: {n}.")).unwrap_or_default();
                                if let Some(d)=diagnostic.filter(|d|d.has_reason()) {format!("Видимый сеанс Android завершился после запуска.{code} {} [{}]",d.message(),d.code())}
                                else {format!("Видимый сеанс Android завершился после запуска.{code} Причина не определена.")}
                            } else { "Управляемого процесса Android сейчас нет. Можно выбрать режим запуска снова.".into() };
                        }
                    }
                }
                Event::Status(epoch, status) if self.privacy.epoch()==epoch && self.runtime.as_ref().is_some_and(|r|r.settings.headless) => { self.status = status; }
                Event::PreviewReady(epoch) if self.privacy.mode() == TRANSITION && self.privacy.epoch() == epoch => {
                    self.privacy.set(PREVIEW); self.busy = false;
                    self.status = "Локальный просмотр: Telegram остановлен. Нажмите «Обновить кадр».".into();
                }
                Event::ReadHint(epoch,answer)=>self.receive_home_hint(epoch,answer),
                Event::GameFrame(epoch,result) if self.privacy.preview(epoch)=>{
                    self.preview_busy=false;
                    match result{
                        Ok((px,finding))=>{
                            let image=egui::ColorImage::from_rgba_unmultiplied([px.width as usize,px.height as usize], &px.rgba);
                            let texture=ctx.load_texture("inspected-game-frame",image,egui::TextureOptions::LINEAR);
                            self.display=Some(DisplayFrame{texture,width:px.width,height:px.height});
                            self.guide.result=Some(finding);
                            self.status="Разобран один локальный кадр. Команды в Android не отправлялись.".into();
                        }
                        Err(_)=>self.status="Не удалось получить игровой кадр. Проверьте скрытый Android.".into(),
                    }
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
                Event::BotStopped(result) => {
                    // A Stop/transition can race a response from an in-flight request.
                    let stopping = self.bot_state == BotState::Stopping || self.bot_stop.as_ref().is_some_and(|s| s.load(Ordering::Acquire));
                    self.telegram_issue = if stopping { None } else { result.err() };
                    self.link_ui.end(self.local_session.as_deref());
                    self.bot_state = BotState::Stopped; self.bot_stop = None;
                    if let Some(pending) = self.pending.take() { self.perform(pending); }
                    else {
                        self.privacy.set(IDLE);
                        self.status = self.telegram_issue.map(TelegramReceiverIssue::hint_ru).unwrap_or("Telegram остановлен.").into();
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
                            PairingOutcome::Failed(issue) => {
                                self.pairing_id = None;
                                self.telegram_issue = Some(issue);
                                self.status = issue.hint_ru().into();
                            }
                        }
                    }
                }
                Event::LocalResult{text,tracker_enabled,persistent}=>{
                    self.local_ui.busy=false;self.local_ui.result=text;self.local_ui.tracker_enabled=tracker_enabled;self.local_ui.persistent=persistent;
                }
                _ => {} // Stale privacy epoch; discard frame/action result.
            }
        }
        self.finish_deferred_stop();
    }
    fn request_frame(&mut self) {
        if self.privacy.mode() != PREVIEW || self.preview_busy { return; }
        self.discard_frame(); self.preview_busy = true;
        self.status = "Получаем один локальный кадр…".into();
        self.post(Work::Refresh(self.privacy.epoch()));
    }
    fn local_action(&mut self, work: Work) {
        if self.privacy.mode() != PREVIEW || self.preview_busy { return; }
        self.discard_frame(); self.preview_busy = true;
        self.post(work);
    }
    fn close_preview(&mut self) {
        self.privacy.set(IDLE); self.clear_preview();
        self.status = "Просмотр закрыт. Telegram остаётся остановленным до ручного запуска.".into();
    }
}
impl Drop for LapApp {
    fn drop(&mut self) {
        self.cancel_launch();
        self.privacy.set(IDLE); self.stop_bot_flag();
        self.multi.stop_all();
        self.cancel_pairing(); self.cancel_provision();
        self.clear_preview(); self.token.clear(); self.tracker_key.clear();
        self.tray=None;
        if let Some(worker)=self.local_worker.take(){let _=worker.send(LocalWork::Shutdown);}
        let _ = self.worker.send(Work::Shutdown);
        if let Some(join) = self.worker_join.take() { let _ = join.join(); }
        if let Some(join)=self.local_join.take(){let _=join.join();}
        report(&self.dev, DevEvent::AppExit, DevClass::Succeeded, None);
    }
}

fn pixel_at(rect: egui::Rect, pos: egui::Pos2, width: u32, height: u32) -> (u32,u32) {
    let x = (((pos.x - rect.left()) / rect.width()) * width as f32).floor().clamp(0.0, (width - 1) as f32) as u32;
    let y = (((pos.y - rect.top()) / rect.height()) * height as f32).floor().clamp(0.0, (height - 1) as f32) as u32;
    (x,y)
}

impl LapApp {
    fn switch_tab(&mut self, tab: Tab) {
        if self.tab != tab { self.close_home_inspection(); self.host_budget.hide(); }
        if self.tab == Tab::Tools && tab != Tab::Tools { self.local_ui.leave_plan(); }
        if self.tab == Tab::Settings && tab != Tab::Settings { self.local_ui.suspend_lab(); self.guide.reset(); }
        if self.tab == Tab::Device && tab != Tab::Device {if self.privacy.mode() == PREVIEW { self.close_preview(); }self.multi.close_preview();self.guide.reset();}
        self.tab = tab;
    }
    fn can_start_bot(&self) -> bool {
        !self.multi.blocks_single()&&!self.busy && self.bot_state == BotState::Stopped && self.privacy.mode() == IDLE
            && self.runtime.as_ref().is_some_and(|r| r.settings.headless && r.ready)
    }
    fn request_launch(&mut self, headless: bool) {
        if self.multi.blocks_single(){self.status="Сначала остановите и закройте реестр нескольких AVD.".into();return;}
        if self.busy { return; }
        if let Some(settings) = self.launch_settings(headless) { self.last_launch_headless=Some(headless); self.transition(Pending::Configure(settings)); if self.tab==Tab::Settings{self.switch_tab(Tab::Overview);} }
        else { self.status = "Укажите путь SDK, имя AVD и порт (0–65535).".into(); }
    }
    fn android_state(&self) -> (&'static str, egui::Color32) {
        if self.multi.owns_registry() { return ("Группа Android", design::VIOLET); }
        if self.multi.blocks_single() { return ("Подготовка группы", design::WARN); }
        if let Some(r) = &self.runtime {
            return if !r.ready { ("Не подтверждён", design::WARN) }
                else if !r.settings.headless { ("Процесс запущен", design::WARN) }
                else { ("Канал в фоне", design::ACCENT) };
        }
        if self.incident!=Incident::NoIncident && !self.busy {
            return if self.incident==Incident::VisibleSessionEnded {("Окно закрыто",design::WARN)} else {("Нужна проверка",design::WARN)};
        }
        match self.setup {
            SetupState::Installing => ("Установка SDK", design::WARN),
            SetupState::Checking => ("Проверка SDK", design::MUTED),
            SetupState::Ready => ("Готов к входу", design::MUTED),
            SetupState::Failed => ("Нужна проверка", design::WARN),
            SetupState::NeedInstall => ("Нужна настройка", design::MUTED),
            SetupState::Unknown => ("Не настроен", design::MUTED),
        }
    }
    fn telegram_state(&self) -> (&'static str, egui::Color32) {
        if self.multi.telegram_pending_or_running(){return ("Группа / переход", design::WARN);}
        match self.bot_state {
            BotState::Running if self.privacy.mode()==REMOTE => ("Ручной доступ", design::VIOLET),
            BotState::Running | BotState::Stopping => ("Остановка", design::WARN),
            BotState::Stopped if self.pairing_stop.is_some() => ("Проверка ID", design::WARN),
            BotState::Stopped => ("Выключен", design::MUTED),
        }
    }
    fn header(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            design::logo(ui);
            ui.label(egui::RichText::new("LAP-auto").size(21.0).strong().color(design::TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (mode, ink) = match self.privacy.mode() {
                    LOGIN => ("Приватный вход", design::WARN),
                    PREVIEW | TRANSITION => ("Приватный режим", design::VIOLET),
                    REMOTE => ("Telegram", design::VIOLET),
                    _ if self.bot_state == BotState::Stopping => ("Остановка бота", design::WARN),
                    _ if self.pairing_stop.is_some() => ("Проверка ID", design::WARN),
                    _ => self.android_state(),
                };
                design::badge(ui, mode, ink);
            });
        });
    }
    fn status_card(&self,ui:&mut egui::Ui) {
        design::card(ui, |ui| {
            ui.horizontal(|ui| {
                if self.busy || self.preview_busy || self.bot_state==BotState::Stopping { ui.spinner(); }
                ui.label(egui::RichText::new("Состояние").size(12.0).strong().color(design::MUTED));
            });
            ui.label(egui::RichText::new(&self.status).size(12.5).color(design::TEXT));
        });
    }
    fn support_panel(&mut self, ui: &mut egui::Ui) {
        let folder=self.dev.lock().ok().and_then(|v|v.as_ref().map(|log|log.folder().to_owned()));
        support_ui::draw(ui,folder.as_deref(),self.incident,self.detail,&mut self.support_feedback);
    }
    // A name (and a pinned port) identifies a guest only within its SDK/AVD
    // directory. Never carry that implicit selection across storage sources.
    // These controls are editable only while the single runtime is stopped.
    fn manual_source_changed(&mut self) {
        self.avd_root = None;
        self.avd_choices.clear();
        self.avd_name.clear();
        self.manual_binding_changed();
        self.status = "Источник AVD изменён. Найдите или введите имя профиля заново.".into();
    }
    fn manual_binding_changed(&mut self) {
        // Subsequent refreshes must not reverse the explicit deselection.
        self.require_manual_avd_choice = true;
        self.grpc_port = "0".into();
        self.setup = SetupState::Unknown;
        self.keyboard = Default::default();
        self.last_launch_headless = None;
        self.begin_attempt(); // old diagnostics do not describe the new target
    }
    fn manual_sdk(&mut self, ui:&mut egui::Ui) {
        let editable=self.runtime.is_none()&&!self.busy;
        ui.add_enabled_ui(editable, |ui| {
            design::muted(ui,"Путь к emulator.exe из Android SDK");
            if ui.add(egui::TextEdit::singleline(&mut self.emulator_path).desired_width(ui.available_width()).hint_text("Путь Android SDK")).changed() {
                self.manual_source_changed();
            }
            if self.avd_root.is_some() {
                design::muted(ui,"Выбрана локальная управляемая папка AVD. Поиск выполняется именно в ней.");
                if design::action(ui,"Стандартная папка AVD",Icon::Close,false,true).clicked() {
                    self.manual_source_changed();
                }
            }
            if design::action(ui,"Найти AVD",Icon::Search,false,!self.emulator_path.trim().is_empty()).clicked() { self.discover_avds(); }
            design::muted(ui,"Имя существующего AVD");
            let mut profile_changed = false;
            if !self.avd_choices.is_empty() {
                egui::ComboBox::from_id_salt("portrait-avd-choice").width(ui.available_width())
                    .selected_text(if self.avd_name.is_empty(){"Выберите AVD"}else{self.avd_name.as_str()})
                    .show_ui(ui, |ui| {
                        for name in &self.avd_choices {
                            profile_changed |= ui.selectable_value(&mut self.avd_name,name.clone(),name.as_str()).changed();
                        }
                    });
            }
            profile_changed |= ui.add(egui::TextEdit::singleline(&mut self.avd_name).desired_width(ui.available_width()).hint_text("Имя AVD")).changed();
            if profile_changed { self.manual_binding_changed(); }
            design::muted(ui,"Ожидаемый локальный gRPC-порт · 0 = авто");
            ui.add(egui::TextEdit::singleline(&mut self.grpc_port).desired_width(ui.available_width()));
            ui.hyperlink_to("Документация Android Studio / AVD","https://developer.android.com/studio/run/managing-avds");
        });
        if self.runtime.is_none() {
            let ready=self.launch_settings(true).is_some()&&!self.busy;
            if design::action(ui,"Запустить выбранный AVD",Icon::Play,false,ready).clicked() {self.request_launch(true);}
            if design::action(ui,"Видимый Google-вход",Icon::Shield,false,ready).clicked(){self.request_launch(false);}
        }
    }
    fn overview_view(&mut self,ui:&mut egui::Ui){if self.home_inspector.open{self.home_inspection_view(ui);}else{self.simple_home(ui);}}
    fn device_view(&mut self,ui:&mut egui::Ui,ctx:&egui::Context) {
        if self.multi.owns_registry(){self.multi_view=true;}
        if self.multi_view {
            design::section(ui,"Аккаунты Android","Отдельные Android-сеансы.");
            if !self.multi.blocks_single() && ui.link("Вернуться к одному Android").clicked(){self.multi.close_preview();self.multi_view=false;self.switch_tab(Tab::Overview);return;}
            let can_mutate=self.runtime.is_none()&&!self.busy&&self.bot_state==BotState::Stopped&&self.privacy.mode()==IDLE;
            self.multi.draw(ui,ctx,can_mutate);
            if let Some(runtime)=self.multi.take_login_request(){if can_mutate&&!self.multi.blocks_single(){self.accept_provisioned_runtime(runtime, None);self.multi_view=false;self.setup_open=true;self.last_launch_headless=None;self.switch_tab(Tab::Overview);self.status="Выбран отдельный Android. Откройте официальное видимое окно для входа в Google.".into();}}
            return;
        }
        if !self.runtime.as_ref().is_some_and(|r|r.settings.headless && r.ready){self.simple_home(ui);return;}
        design::section(ui,"Игровой экран","Ручное управление · без автоматической игры.");
        if self.privacy.mode()!=PREVIEW {
            let ready=!self.busy&&self.runtime.as_ref().is_some_and(|r|r.ready&&r.settings.headless);
            design::card(ui,|ui| {
                design::placeholder(ui,Icon::Device,"Экран пока закрыт",if self.bot_state==BotState::Running{"Открытие локального экрана сначала остановит Telegram."}else{"Откройте локальный просмотр и получите кадр Android."});
                if design::action(ui,"Открыть игровой экран",Icon::Eye,true,ready).clicked(){self.transition(Pending::Preview);}
            });
            self.status_card(ui);return;
        }
        design::card(ui,|ui| {
            ui.horizontal(|ui| {
                design::badge(ui,"Приватный просмотр",design::ACCENT);
                if self.preview_busy{ui.spinner();}
            });
            ui.horizontal_wrapped(|ui| {
                let epoch=self.privacy.epoch();
                if ui.add_enabled(!self.preview_busy,egui::Button::new("Назад")).clicked(){self.local_action(Work::Key(epoch,ControlKey::Back));}
                if ui.add_enabled(!self.preview_busy,egui::Button::new("Домой")).clicked(){self.local_action(Work::Key(epoch,ControlKey::Home));}
                if ui.button("Закрыть просмотр").clicked(){self.close_preview();}
            });
            if self.display.is_some() && design::action(ui,"Обновить кадр",Icon::Refresh,true,!self.preview_busy).clicked(){self.request_frame();}
            if let Some(frame)=self.display.as_ref() {
                let (width,height,texture)=(frame.width,frame.height,frame.texture.clone());
                design::muted(ui,format!("{} × {} px · клик или свайп",width,height));
                ui.vertical_centered(|ui| {
                    let max_height=(ctx.screen_rect().height()-320.0).clamp(230.0,500.0);
                    let scale=(ui.available_width()/width as f32).min(max_height/height as f32).min(1.0).max(0.01);
                    let size=egui::vec2(width as f32*scale,height as f32*scale);
                    let response=ui.add(egui::Image::new((texture.id(),size)).sense(egui::Sense::click_and_drag()));
                    let epoch=self.privacy.epoch();
                    if let Some(t)=self.guide.result.and_then(Result::ok).flatten().and_then(|r|r.target) {
                        let p=response.rect.min+egui::vec2((t.x as f32+0.5)*size.x/width as f32,(t.y as f32+0.5)*size.y/height as f32);
                        ui.painter().circle_stroke(p,9.0,egui::Stroke::new(2.5,design::ACCENT));
                    }
                    if response.drag_started() {
                        self.drag_start=ui.input(|input|input.pointer.press_origin()).or_else(||response.interact_pointer_pos())
                            .filter(|pos|response.rect.contains(*pos)).map(|pos|pixel_at(response.rect,pos,width,height));
                    }
                    if response.drag_stopped() {
                        let start=self.drag_start.take();
                        let end=response.interact_pointer_pos().or_else(||ui.input(|input|input.pointer.latest_pos())).map(|pos|pixel_at(response.rect,pos,width,height));
                        if let(Some((x1,y1)),Some((x2,y2)))=(start,end){if(x1,y1)!=(x2,y2){self.local_action(Work::Swipe(epoch,x1,y1,x2,y2));}}
                    }else if response.clicked(){
                        if let Some(pos)=response.interact_pointer_pos().filter(|pos|response.rect.contains(*pos)){
                            let(x,y)=pixel_at(response.rect,pos,width,height);self.local_action(Work::Tap(epoch,x,y));
                        }
                    }
                });
                design::muted(ui,"Кадр статический: после действия обновите его вручную.");
            }else if self.privacy.mode()==PREVIEW {
                design::placeholder(ui,Icon::Eye,"Кадр не загружен","Обновление делает один локальный снимок, не передавая его в Telegram.");
                if design::action(ui,"Обновить кадр",Icon::Refresh,true,!self.preview_busy).clicked(){self.request_frame();}
            }
        });
        if self.privacy.mode()==PREVIEW {
            let mut scan=false;
            ui.collapsing("Распознавание экрана (без действий)",|ui|{scan=self.guide.panel(ui,true,self.preview_busy);});
            if scan {
                let (lang,focus)=(self.guide.lang,self.guide.focus);
                self.discard_frame();self.preview_busy=true;
                self.status="Распознаём один свежий кадр только на компьютере…".into();
                self.post(Work::InspectGame(self.privacy.epoch(),lang,focus));
            }
        }
        self.status_card(ui);
    }
    fn tools_view(&mut self,ui:&mut egui::Ui){
        if let Some(command)=self.local_ui.draw(ui,self.local_session.as_deref()){self.dispatch_local(command);}
    }
    fn telegram_settings(&mut self,ui:&mut egui::Ui) {
        design::card(ui,|ui| {
            design::title(ui,Icon::Bot,"Подключение Telegram");
            if self.multi.blocks_single(){design::muted(ui,"Группа управляется в разделе «Игра». Одиночный Telegram отключён до закрытия группы.");return;}
            design::muted(ui,"Создайте отдельного бота через @BotFather. Не отправляйте токен в чат.");
            ui.add_enabled_ui(self.bot_state==BotState::Stopped&&!self.busy,|ui| {
                design::muted(ui,"Токен бота");
                if ui.add(egui::TextEdit::singleline(&mut self.token).password(true).hint_text("Токен BotFather").desired_width(ui.available_width())).changed(){self.pairing_id=None;self.telegram_issue=None;}
                design::muted(ui,"Ваш Telegram ID (несколько через запятую)");
                ui.add(egui::TextEdit::singleline(&mut self.allowed).hint_text("Числовые user ID").desired_width(ui.available_width()));
            });
            if let Some(issue) = self.telegram_issue { ui.label(egui::RichText::new(issue.hint_ru()).color(design::WARN)); }
            let can_pair=validate_token(self.token.trim()).is_ok()&&!self.multi.blocks_single()&&!self.busy&&self.bot_state==BotState::Stopped&&self.privacy.mode()==IDLE&&self.pairing_stop.is_none();
            if design::action(ui,"Получить свой Telegram ID",Icon::Key,false,can_pair).clicked(){self.start_pairing();}
            if let Some(command)=&self.pairing_command {
                design::muted(ui,"Отправьте одноразовую команду своему боту в личном чате:");
                ui.label(egui::RichText::new(command.as_str()).monospace().size(11.5).color(design::ACCENT));
                if design::action(ui,"Копировать команду",Icon::Copy,false,true).clicked(){ui.ctx().copy_text(command.clone());}
            }
            if let Some(stop)=&self.pairing_stop {
                if design::action(ui,"Отменить проверку ID",Icon::Close,false,!stop.load(Ordering::SeqCst)).clicked(){self.cancel_pairing();}
            }
            if let Some(id)=self.pairing_id {
                ui.label(egui::RichText::new(id.to_string()).monospace().size(20.0).color(design::ACCENT));
                design::muted(ui,"Проверьте ID и вставьте вручную в поле разрешённых. Доступ не выдан автоматически.");
                if design::action(ui,"Копировать ID",Icon::Copy,false,true).clicked(){ui.ctx().copy_text(id.to_string());}
                if design::action(ui,"Скрыть ID",Icon::Close,false,true).clicked(){self.pairing_id=None;}
            }
            if self.bot_state==BotState::Running {
                if design::action(ui,"Остановить Telegram",Icon::Stop,true,true).clicked(){self.privacy.set(IDLE);self.stop_bot_flag();self.status="Останавливаем Telegram…".into();}
            } else {
                if design::action(ui,"Запустить Telegram",Icon::Play,true,self.can_start_bot()&&validate_token(self.token.trim()).is_ok()&&parse_allowlist(self.allowed.trim()).is_ok_and(|ids|!ids.is_empty())).clicked(){self.start_bot();}
                if self.bot_state==BotState::Stopping{design::muted(ui,"Дождитесь завершения фонового опроса.");}
                else if !self.can_start_bot(){design::muted(ui,"Сначала запустите Android в фоне. Закройте локальный просмотр и вход в Google.");}
            }
            design::muted(ui,"Бот работает только в личном чате разрешённых пользователей. Токен не сохраняется.");
        });
        if self.status!=INITIAL_HINT && (self.pairing_stop.is_some()||self.pairing_id.is_some()||self.bot_state!=BotState::Stopped||self.telegram_issue.is_some()){design::muted(ui,&self.status);}
    }
    fn settings_view(&mut self,ui:&mut egui::Ui,ctx:&egui::Context) {
        design::section(ui,"Настройки","Подключение Telegram и редкие параметры.");
        let must_show=self.bot_state!=BotState::Stopped||self.pairing_stop.is_some()||self.telegram_issue.is_some();
        design::card(ui,|ui|{
            design::title(ui,Icon::Bot,"Telegram");
            let (state,color)=self.telegram_state();design::badge(ui,state,color);
            design::muted(ui,"Необязательно. Android и План работают без Telegram.");
            if !must_show && design::action(ui,if self.telegram_open{"Свернуть Telegram"}else{"Настроить Telegram"},Icon::Bot,!self.telegram_open,true).clicked(){self.telegram_open=!self.telegram_open;}
        });
        if self.telegram_open||must_show{self.telegram_settings(ui);}
        if design::action(ui,if self.advanced_open{"Свернуть дополнительные инструменты"}else{"Дополнительные инструменты"},Icon::Settings,false,true).clicked(){
            self.advanced_open=!self.advanced_open;
            if !self.advanced_open{self.guide.reset();self.local_ui.suspend_lab();}
        }
        if self.advanced_open{
            login_ui::graphics_settings(ui, &mut self.next_visible_graphics);
            design::muted(ui,"Ручные расчёты, обучение, несколько аккаунтов и диагностика. Стенды не управляют настоящей игрой.");
            if let Some(command)=self.local_ui.draw_advanced(ui){self.dispatch_local(command);}
            if self.privacy.mode()==IDLE&&self.bot_state==BotState::Stopped&&!self.multi.blocks_single(){
                self.guide.panel(ui,false,false);
            }
            if design::action(ui,"Несколько аккаунтов (2–5)",Icon::Device,false,true).clicked(){self.multi_view=true;self.switch_tab(Tab::Device);}
            ui.collapsing("Связать профиль плана с Telegram",|ui|{
                self.link_ui.draw(ui,self.local_session.as_deref(),self.bot_state==BotState::Running&&self.privacy.mode()==REMOTE,self.local_ui.busy);
            });
        design::card(ui,|ui| {
            design::title(ui,Icon::Link,"Tracker через Telegram");
            ui.collapsing("Ключ и разрешение",|ui| {
            ui.add_enabled_ui(self.bot_state==BotState::Stopped&&!self.busy,|ui| {
                if ui.checkbox(&mut self.tracker_enabled,"Разрешить read-only Tracker").changed()&&!self.tracker_enabled{self.tracker_key.clear();}
                if self.tracker_enabled {
                    design::muted(ui,"Локальный API-ключ стороннего сервиса");
                    ui.add(egui::TextEdit::singleline(&mut self.tracker_key).password(true).hint_text("API-ключ").desired_width(ui.available_width()));
                }
            });
            });
            design::muted(ui,"По умолчанию выключено. При включении запросы /tracker используют стороннего поставщика и локальные ограничения частоты; данные могут запаздывать.");
        });
        design::card(ui,|ui| {
            design::title(ui,Icon::Settings,"Ручная настройка Android");
            ui.collapsing("Путь Android и устройство",|ui|self.manual_sdk(ui));
            design::muted(ui,"Путь и токены не сохраняются на диск приложением. Управляемый SDK и AVD остаются в локальной директории пользователя.");
        });
        design::card(ui,|ui| {
            design::title(ui,Icon::Settings,"Работа в фоне");
            ui.collapsing("Закрытие окна и выход",|ui| {
            let mut keep=self.background.keep_running;
            if ui.checkbox(&mut keep,"Оставлять приложение работающим после закрытия окна").changed(){self.set_keep_running(keep,ctx);}
            design::muted(ui,if self.tray.is_some(){"В трее доступны открытие окна, остановка и явный выход."}else{"По умолчанию закрытие завершает процесс. При фоновом режиме без трея окно остаётся на панели задач."});
            design::muted(ui,"Автозапуск Windows не включается. Скрытие закрывает локальный просмотр и не возобновляет Telegram автоматически.");
            if design::action(ui,"Свернуть окно",Icon::Arrow,false,!self.background.exiting).clicked(){let action=self.background.minimize(self.tray.is_some());self.apply_window_action(action,ctx);}
            if design::action(ui,"Остановить Android и Telegram",Icon::Stop,false,true).clicked(){self.request_stop_all();}
            if design::action(ui,"Явный выход",Icon::Close,false,true).clicked(){let action=self.background.exit();self.apply_window_action(action,ctx);}
            });
        });
        ui.collapsing("Журнал запуска",|ui|self.support_panel(ui));
        }else{self.local_ui.suspend_lab();}
        ui.vertical_centered(|ui| {design::muted(ui,format!("LAP-auto · v{} · {}",env!("CARGO_PKG_VERSION"),dev_log::short_build_id()));});
    }
}

impl LapApp {
    fn render(&mut self,ctx:&egui::Context)->(f32,f32){
        self.drain_events(ctx);
        self.multi.drain(ctx);
        if ctx.input(|i|i.viewport().minimized==Some(true)){self.close_home_inspection();self.multi.close_preview();}
        // Bot settings are immutable while running. If a changed identity set
        // is ever observed, revoke and stop rather than leave a stale route.
        if self.bot_state==BotState::Running&&!self.link_ui.allowlist_matches(parse_allowlist(self.allowed.trim()).ok().as_ref()){
            self.privacy.set(IDLE);self.stop_bot_flag();self.status="Список Telegram ID изменён; доступ отозван, остановка бота.".into();
        }
        self.process_window_events(ctx);
        if self.background.exiting{return(0.0,0.0);}
        ctx.request_repaint_after(self.controller_repaint_interval(ctx.input(|i| i.viewport().focused)));
        egui::TopBottomPanel::top("portrait-header").frame(egui::Frame::new().fill(design::PANEL).inner_margin(egui::Margin::symmetric(14,11))).show(ctx,|ui|self.header(ui));
        egui::TopBottomPanel::bottom("portrait-nav").exact_height(64.0)
            .frame(egui::Frame::new().fill(design::PANEL).inner_margin(egui::Margin::symmetric(10,6)))
            .show(ctx,|ui|{
                let width=((ui.available_width()-3.0*ui.spacing().item_spacing.x)/4.0).max(60.0);
                ui.horizontal(|ui|{for tab in[Tab::Overview,Tab::Device,Tab::Tools,Tab::Settings]{
                    let available=tab!=Tab::Device || self.multi_view || self.multi.blocks_single() || self.runtime.as_ref().is_some_and(|r|r.settings.headless&&r.ready);
                    if design::tab_item(ui,tab,self.tab,width,available).clicked(){self.switch_tab(tab);}
                }});
            });
        egui::CentralPanel::default().frame(egui::Frame::new().fill(design::BG).inner_margin(egui::Margin::symmetric(14,12)))
            .show(ctx,|ui|{egui::ScrollArea::vertical().id_salt(("portrait-page",self.tab as u8,self.tab==Tab::Device&&self.multi_view)).auto_shrink([false,false]).show(ui,|ui|{
                let available=ui.available_width();
                ui.set_min_width(available);
                match self.tab {Tab::Overview=>self.overview_view(ui),Tab::Device=>self.device_view(ui,ctx),Tab::Tools=>self.tools_view(ui),Tab::Settings=>self.settings_view(ui,ctx)};
                (available,ui.min_rect().width())
            }).inner}).inner
    }
}
impl eframe::App for LapApp {
    fn update(&mut self,ctx:&egui::Context,_:&mut eframe::Frame){let _=self.render(ctx);}
}

fn check_local()->bool {
    let Ok(session)=LocalSaas::new(1)else{return false;};
    if session.tracker_enabled(){return false;}
    let added=session.execute_at(LocalAction::Planner(PlannerAction::AddTask{category:Category::Construction,minutes:1,label:"offline smoke".into()}),10);
    let tasks=session.execute_at(LocalAction::Planner(PlannerAction::Tasks),10);
    let estimate=session.execute_at(LocalAction::Planner(PlannerAction::CalcTime{minutes:60,bonus_percent:100}),10);
    let disabled_tracker=session.execute_at(LocalAction::Tracker(TrackerAction::Status),10);
    added.is_ok()&&tasks.is_ok_and(|text|text.contains("offline smoke"))&&estimate.is_ok_and(|text|text.contains("0 ч 30 мин"))&&disabled_tracker.is_ok()
}
fn main() -> std::process::ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [] => {}
        [arg] if arg == "--help" || arg == "-h" => {
            println!("LAP-auto native GUI — launch without arguments. --check-config: offline startup check. --check-local: no-token local module smoke. --version: package version.");
            return std::process::ExitCode::SUCCESS;
        }
        [arg] if arg == "--version" => {
            println!("lap-auto {} ({})", env!("CARGO_PKG_VERSION"), dev_log::short_build_id());
            return std::process::ExitCode::SUCCESS;
        }
        [arg] if arg.to_str().is_some_and(|s|s.starts_with("--check-build=")) => {
            let expected=arg.to_str().and_then(|s|s.strip_prefix("--check-build=")).unwrap_or("");
            return if dev_log::matches_packaged_commit(expected){std::process::ExitCode::SUCCESS}else{std::process::ExitCode::from(2)};
        }
        [arg] if arg=="--check-field-ocr"=>{
            return if lap_field_guide::reader::packaged_smoke(){std::process::ExitCode::SUCCESS}else{std::process::ExitCode::FAILURE};
        }
        [arg] if arg=="--check-expeditions"=>{return if lap_field_guide::expeditions::smoke(){std::process::ExitCode::SUCCESS}else{std::process::ExitCode::FAILURE};}
        [arg] if arg=="--check-game-routine"=>{
            let r=lap_field_guide::replay::run_demo();
            return if lap_field_guide::city_stock_sim::run_all().iter().chain(&lap_field_guide::city_stock_sim::run_workshops()).all(|r|r.verified()) && r.state==lap_field_guide::replay::ReplayState::ModeledCollectionVerified && lap_field_guide::daily_sim::run_demo().0{std::process::ExitCode::SUCCESS}else{std::process::ExitCode::FAILURE};
        }
        [arg,before,after,lang] if arg=="--replay-game"=>{
            let lang=if lang=="en"{GameLanguage::English}else if lang=="ru"{GameLanguage::Russian}else{return std::process::ExitCode::from(2);};
            let result=lap_field_guide::reader::default_provider(lang).and_then(|p|lap_field_guide::reader::compare_pngs(std::path::Path::new(before),std::path::Path::new(after),&p));
            return match result{Ok(report)=>{println!("{}",report.message);std::process::ExitCode::SUCCESS},Err(reason)=>{eprintln!("{reason}");std::process::ExitCode::FAILURE}};
        }
        [arg] if arg == "--check-sdk-repair" => {
            return if lap_provision::sdk_repair_smoke(){std::process::ExitCode::SUCCESS}else{std::process::ExitCode::FAILURE};
        }
        [arg] if arg == "--check-diagnostics" => {
            return if dev_log::check_fixture() { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::FAILURE };
        }
        [arg] if arg == "--check-local" => {
            if check_local(){println!("Local planner and calculators available without Telegram token, emulator, or network.");return std::process::ExitCode::SUCCESS;}
            eprintln!("Offline local smoke failed.");return std::process::ExitCode::FAILURE;
        }
        [arg] if arg == "--check-config" => {
            println!("GUI executable available; configuration is supplied interactively. No network or emulator checks performed.");
            return std::process::ExitCode::SUCCESS;
        }
        _ => { eprintln!("Unsupported command-line option."); return std::process::ExitCode::from(2); }
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([414.0, 860.0]).with_min_inner_size([360.0, 620.0]).with_icon(Arc::new(design::app_icon())),
        ..Default::default()
    };
    match eframe::run_native("LAP-auto", options, Box::new(|cc| { design::configure(&cc.egui_ctx); let mut app=LapApp::with_dev_log(DevLog::open(), Some(cc.egui_ctx.clone())); app.detect_setup(); Ok(Box::new(app)) })) {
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
    fn narrow_portrait_views_have_bounded_layout_without_device_or_network() {
        let mut app=LapApp::new();
        let ctx=egui::Context::default();design::configure(&ctx);
        app.setup=SetupState::NeedInstall;
        app.setup_message="Synthetic setup status".into();
        for width in [360.0,390.0,414.0,420.0] { for tab in [Tab::Overview,Tab::Device,Tab::Tools,Tab::Settings] {
            app.tab=tab;
            let mut used=(0.0,0.0);
            let output=ctx.run(egui::RawInput {screen_rect:Some(egui::Rect::from_min_size(egui::pos2(0.0,0.0),egui::vec2(width,800.0))), ..Default::default()},|ctx| {used=app.render(ctx);});
            assert!(!output.shapes.is_empty());
            assert!(used.0.is_finite()&&used.1.is_finite());
            assert!(used.1 <= used.0+4.0,"portrait content overflows: available {}, used {}",used.0,used.1);
        } }
    }
    // Drive actual rendered widgets by their painted labels instead of assigning the tab.
    fn portrait_frame(app:&mut LapApp, ctx:&egui::Context, w:f32, events:Vec<egui::Event>) -> egui::FullOutput {
        ctx.run(egui::RawInput{
            screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(w,720.0))),
            events,..Default::default()
        },|ctx| {
            let (available,used)=app.render(ctx);
            assert!(used<=available+2.0,"{used} exceeds {available} at {w}");
        })
    }
    fn text_at(out:&egui::FullOutput, text:&str)->Option<egui::Pos2>{
        out.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text()==text => {
                let r=t.visual_bounding_rect();
                (s.clip_rect.contains(r.center())).then_some(r.center())
            }
            _=>None,
        })
    }
    fn click_label(app:&mut LapApp,ctx:&egui::Context,w:f32,label:&str){
        let page=portrait_frame(app,ctx,w,vec![]);
        let pos=text_at(&page,label).unwrap_or_else(|| panic!("missing visible control {label:?} at {w}"));
        for pressed in [true,false] {
            portrait_frame(app,ctx,w,vec![egui::Event::PointerMoved(pos),egui::Event::PointerButton {
                pos,button:egui::PointerButton::Primary,pressed,modifiers:Default::default()
            }]);
        }
    }
    mod home_inspect_tests { include!("home_inspect_tests.rs"); }
    #[test]
    fn portrait_home_routes_real_clicks_without_android_or_a_token() {
        for w in [360.,390.,420.] {
            let mut app=LapApp::new();let ctx=egui::Context::default();design::configure(&ctx);ctx.style_mut(|s|s.animation_time=0.);
            let (work,calls)=mpsc::channel();app.worker=work;app.worker_join.take().unwrap().join().unwrap();
            let page=portrait_frame(&mut app,&ctx,w,vec![]);
            for label in ["Настроить Android","Подключить Telegram","Главная","Игра","План","Настройки"]{assert!(text_at(&page,label).is_some(),"missing {label} at {w}");}
            for absent in ["Открыть план","Установить Android SDK","Экспедиции · стенд","Войти в Google"]{assert!(text_at(&page,absent).is_none());}
            click_label(&mut app,&ctx,w,"Игра");assert!(app.tab==Tab::Overview,"game unavailable before setup");
            click_label(&mut app,&ctx,w,"Настроить Android");assert!(matches!(calls.try_recv(),Ok(Work::DetectSetup)));assert!(app.setup==SetupState::Checking);
            let provisioned=ProvisionedRuntime{emulator_path:PathBuf::from("fixture-emulator"),avd_name:"Fixture_AVD".into(),avd_root:None};
            app.tx.send(Event::SetupDetected(Ok(ProvisionPlan{existing_runtime:Some(provisioned.clone()),java_home:Some(PathBuf::from("fixture-java")),managed_platform_tools_missing:false,managed_runtime_needs_repair:false,managed_sdk_root:PathBuf::from("fixture-sdk"),managed_avd_root:PathBuf::from("fixture-avd")}),None)).unwrap();
            click_label(&mut app,&ctx,w,"Войти в Google");
            let settings=match calls.try_recv().unwrap(){Work::Reconfigure(_,settings,_)=>settings,_=>panic!("expected visible launch")};assert!(!settings.headless&&app.tab==Tab::Overview);
            app.tx.send(Event::Runtime(app.attempt,Some(RuntimeInfo{control:Arc::new(ManagedEmulator::new(settings.config()).unwrap()),settings,ready:true}),true,None)).unwrap();
            assert!(text_at(&portrait_frame(&mut app,&ctx,w,vec![]),LOGIN_DONE).is_some());
            click_label(&mut app,&ctx,w,LOGIN_DONE);
            let settings=match calls.try_recv().unwrap(){Work::Reconfigure(_,settings,_)=>settings,_=>panic!("expected background launch")};assert!(settings.headless&&app.tab==Tab::Overview);
            app.tx.send(Event::Runtime(app.attempt,Some(RuntimeInfo{control:Arc::new(ManagedEmulator::new(settings.config()).unwrap()),settings,ready:true}),true,None)).unwrap();
            click_label(&mut app,&ctx,w,"Открыть игровой экран");assert!(app.tab==Tab::Device&&matches!(calls.try_recv(),Ok(Work::Barrier(_))));
            click_label(&mut app,&ctx,w,"План");assert!(app.tab==Tab::Tools);
            assert!(text_at(&portrait_frame(&mut app,&ctx,w,vec![]),"Мой план").is_some());
            click_label(&mut app,&ctx,w,"Настройки");assert!(app.tab==Tab::Settings);
            assert!(text_at(&portrait_frame(&mut app,&ctx,w,vec![]),"Дополнительные инструменты").is_some());
            click_label(&mut app,&ctx,w,"Главная");assert!(app.tab==Tab::Overview);
            assert!(app.token.is_empty()&&app.bot_state==BotState::Stopped);
        }
    }
    #[test]
    fn graphics_selection_only_applies_to_the_next_visible_launch() {
        for width in [360.,420.] {
            let mut app=LapApp::new(); let ctx=egui::Context::default();
            design::configure(&ctx); ctx.style_mut(|s|s.animation_time=0.);
            let (work,calls)=mpsc::channel(); app.worker=work; app.worker_join.take().unwrap().join().unwrap();
            app.setup=SetupState::Ready; app.emulator_path="fixture".into(); app.avd_name="Fixture_AVD".into();
            let page=portrait_frame(&mut app,&ctx,width,vec![]);
            assert!(text_at(&page,"Графика окна Android").is_none());
            click_label(&mut app,&ctx,width,"Настройки");
            click_label(&mut app,&ctx,width,"Дополнительные инструменты");
            click_label(&mut app,&ctx,width,"Авто (рекомендуется)");
            click_label(&mut app,&ctx,width,"Видеокарта компьютера");
            assert!(calls.try_recv().is_err());
            assert_eq!(app.next_visible_graphics, VisibleGraphics::Host);
            assert_eq!(app.launch_settings(true).unwrap().visible_graphics, VisibleGraphics::Auto);
            click_label(&mut app,&ctx,width,"Главная");
            click_label(&mut app,&ctx,width,"Войти в Google");
            let (attempt,settings)=match calls.try_recv().unwrap(){Work::Reconfigure(a,s,_)=>(a,s),_=>panic!("expected launch")};
            assert!(!settings.headless); assert_eq!(settings.visible_graphics, VisibleGraphics::Host);
            app.tx.send(Event::Runtime(attempt,Some(RuntimeInfo{control:Arc::new(ManagedEmulator::new(settings.config()).unwrap()),settings,ready:true}),true,None)).unwrap();
            let page=portrait_frame(&mut app,&ctx,width,vec![]);
            assert!(text_at(&page,"Окно тормозит или не печатает?").is_some());
            click_label(&mut app,&ctx,width,"Окно тормозит или не печатает?");
            assert_eq!(app.privacy.mode(),LOGIN);
            click_label(&mut app,&ctx,width,"Настройки");
            click_label(&mut app,&ctx,width,"Видеокарта компьютера");
            click_label(&mut app,&ctx,width,"Программная графика");
            assert_eq!(app.next_visible_graphics,VisibleGraphics::Software);
            assert_eq!(app.runtime.as_ref().unwrap().settings.visible_graphics,VisibleGraphics::Host);
            assert_eq!(app.launch_settings(false).unwrap().visible_graphics,VisibleGraphics::Software);
            assert!(calls.try_recv().is_err(), "settings and help must not interrupt login");
        }
    }
    #[test]
    fn keyboard_repair_requires_consent_for_the_selected_idle_profile() {
        use lap_provision::ManagedKeyboardState::*;
        use login_ui::KeyboardWork::*;
        for width in [360.,420.] {
            let mut app=LapApp::new(); let ctx=egui::Context::default(); design::configure(&ctx);
            let (work,calls)=mpsc::channel(); app.worker=work; app.worker_join.take().unwrap().join().unwrap();
            let target=ProvisionedRuntime{emulator_path:"fixture".into(),avd_name:"LAP_Auto".into(),avd_root:Some("owned-fixture".into())};
            app.accept_provisioned_runtime(target.clone(), None);
            let epoch=app.privacy.epoch();
            assert!(matches!(calls.try_recv(),Ok(Work::Keyboard(e, ref t, Inspect)) if e==epoch && *t==target));
            let btn="Включить клавиатуру и войти";
            let draw=|app:&mut LapApp|portrait_frame(app,&ctx,width,vec![]);
            assert!(text_at(&draw(&mut app),btn).is_none());
            for state in [Unmanaged, Unavailable, Enabled] {
                app.tx.send(Event::Keyboard(epoch,target.clone(),Inspect,state)).unwrap();
                assert!(text_at(&draw(&mut app),btn).is_none());
            }
            let mut wrong=target.clone(); wrong.avd_name="other".into();
            app.tx.send(Event::Keyboard(epoch,wrong.clone(),Inspect,NeedsEnable)).unwrap();
            app.tx.send(Event::Keyboard(epoch.wrapping_add(1),target.clone(),Inspect,NeedsEnable)).unwrap();
            assert!(text_at(&draw(&mut app),btn).is_none());
            app.tx.send(Event::Keyboard(epoch,target.clone(),Inspect,NeedsEnable)).unwrap();
            let page=draw(&mut app);
            assert!(text_at(&page,btn).is_some() && text_at(&page,"Открыть без изменений").is_some());
            assert!(calls.try_recv().is_err(), "inspection must not auto-edit or block login");
            click_label(&mut app,&ctx,width,btn);
            assert!(matches!(calls.try_recv(),Ok(Work::Keyboard(e, ref t, Enable)) if e==epoch && *t==target));
            assert!(app.busy && app.runtime.is_none());
            app.tx.send(Event::Keyboard(epoch,wrong.clone(),Enable,Enabled)).unwrap();
            app.tx.send(Event::Keyboard(epoch.wrapping_add(1),target.clone(),Enable,Enabled)).unwrap();
            draw(&mut app);assert!(app.busy,"unrelated results cannot finish the edit");
            app.tx.send(Event::Keyboard(epoch,target.clone(),Enable,Enabled)).unwrap();
            let page=draw(&mut app);assert!(app.busy && text_at(&page,btn).is_none());
            assert!(matches!(calls.try_recv(),Ok(Work::Reconfigure(_,ref run,_)) if !run.headless && run.avd==target.avd_name && run.visible_graphics==VisibleGraphics::Auto));
            assert!(calls.try_recv().is_err(),"one explicit click starts at most one login");
        }
    }
    #[test]
    fn one_shot_host_and_repair_never_override_default_or_launch_on_uncertainty() {
        use lap_provision::ManagedKeyboardState::*;
        use login_ui::KeyboardWork::Enable;
        let width=360.;
        for scenario in ["normal","repair","reject","cancel"] {
            let mut app=LapApp::new();let ctx=egui::Context::default();design::configure(&ctx);
            ctx.style_mut(|s|s.animation_time=0.);
            let (work,calls)=mpsc::channel();app.worker=work;app.worker_join.take().unwrap().join().unwrap();
            let target=ProvisionedRuntime{emulator_path:"fixture".into(),avd_name:"LAP_Auto".into(),avd_root:Some("owned-fixture".into())};
            // State arrives from the initial worker probe in the same event as
            // profile selection; no transient default CTA or edit of an AVD.
            let state=if scenario=="normal"{Enabled}else{NeedsEnable};
            app.tx.send(Event::SetupDetected(Ok(ProvisionPlan{existing_runtime:Some(target.clone()),java_home:None,
                managed_platform_tools_missing:false,managed_runtime_needs_repair:false,managed_sdk_root:PathBuf::new(),managed_avd_root:PathBuf::new()}),Some(state))).unwrap();
            let page=portrait_frame(&mut app,&ctx,width,vec![]);
            assert_eq!(text_at(&page,"Включить клавиатуру и войти").is_some(),scenario!="normal");
            assert!(calls.try_recv().is_err());
            click_label(&mut app,&ctx,width,"Окно тормозит или не печатает?");
            click_label(&mut app,&ctx,width,if scenario=="normal"{"Открыть с видеокартой"}else{"Войти с клавиатурой и видеокартой"});
            if scenario!="normal" {
                let epoch=app.privacy.epoch();
                assert!(matches!(calls.try_recv(),Ok(Work::Keyboard(e, ref t, Enable)) if e==epoch && *t==target));
                if scenario=="cancel" {app.request_stop_all();}
                app.tx.send(Event::Keyboard(epoch,target.clone(),Enable,if scenario=="reject"{Unavailable}else{Enabled})).unwrap();
                portrait_frame(&mut app,&ctx,width,vec![]);
            }
            assert_eq!(app.next_visible_graphics,VisibleGraphics::Auto);
            if matches!(scenario,"reject"|"cancel") {
                assert!(calls.try_recv().is_err() && app.runtime.is_none() && !app.busy);
                if scenario=="reject" {
                    let page=portrait_frame(&mut app,&ctx,width,vec![]);
                    let retry="Проверить клавиатуру и войти";
                    assert!(text_at(&page,retry).is_some() && text_at(&page,"Открыть без изменений").is_some());
                    assert!(text_at(&page,"Включить клавиатуру и войти").is_none(),"do not present uncertain state as confirmed");
                    assert!(calls.try_recv().is_err(),"no automatic retry");
                    click_label(&mut app,&ctx,width,retry);
                    assert!(matches!(calls.try_recv(),Ok(Work::Keyboard(_,ref t,Enable)) if *t==target));
                    assert!(calls.try_recv().is_err(),"no launch until keyboard readback");
                }
            } else {
                assert!(matches!(calls.try_recv(),Ok(Work::Reconfigure(_,ref run,_)) if !run.headless && run.avd==target.avd_name && run.visible_graphics==VisibleGraphics::Host));
                assert!(calls.try_recv().is_err());
            }
        }
    }
    #[test]
    fn renderer_evidence_is_current_and_never_treated_as_boot_or_hardware() {
        let w=360.;
        let mut app=LapApp::new();let ctx=egui::Context::default();design::configure(&ctx);ctx.style_mut(|s|s.animation_time=0.);
        let (work,calls)=mpsc::channel();app.worker=work;app.worker_join.take().unwrap().join().unwrap();
        app.setup=SetupState::Ready;app.emulator_path="fixture".into();app.avd_name="Fixture_AVD".into();
        click_label(&mut app,&ctx,w,"Войти в Google");
        let (attempt,settings)=match calls.try_recv().unwrap(){Work::Reconfigure(a,s,_)=>(a,s),_=>panic!("expected launch")};
        let runtime=RuntimeInfo{control:Arc::new(ManagedEmulator::new(settings.config()).unwrap()),settings,ready:true};
        app.tx.send(Event::Runtime(attempt,Some(runtime),true,None)).unwrap();
        let notice="SDK сообщает о программной графике";
        let page=portrait_frame(&mut app,&ctx,w,vec![]);
        assert!(text_at(&page,notice).is_none());
        let epoch=app.privacy.epoch();
        app.tx.send(Event::GraphicsObserved(epoch.wrapping_add(1),VisibleGraphicsObservation::SoftwareAdapterReported)).unwrap();
        assert!(text_at(&portrait_frame(&mut app,&ctx,w,vec![]),notice).is_none());
        app.tx.send(Event::GraphicsObserved(epoch,VisibleGraphicsObservation::SoftwareAdapterReported)).unwrap();
        app.tx.send(Event::GraphicsObserved(epoch,VisibleGraphicsObservation::Unknown)).unwrap();
        let page=portrait_frame(&mut app,&ctx,w,vec![]);
        assert!(text_at(&page,notice).is_some());
        assert_eq!(app.privacy.mode(),LOGIN);
        assert!(app.status.contains("не проверены"));
        click_label(&mut app,&ctx,w,"Игра сообщает об ошибке [1051]?");
        assert!(calls.try_recv().is_err(),"game error advice must not control device or change privacy");
        app.begin_attempt();
        assert!(text_at(&portrait_frame(&mut app,&ctx,w,vec![]),notice).is_none());
    }
    #[test]
    fn one_shot_software_is_available_from_home_without_changing_avd_preference() {
        let w=420.;
        let mut app=LapApp::new();let ctx=egui::Context::default();design::configure(&ctx);ctx.style_mut(|s|s.animation_time=0.);
        let (work,calls)=mpsc::channel();app.worker=work;app.worker_join.take().unwrap().join().unwrap();
        app.setup=SetupState::Ready;app.emulator_path="fixture".into();app.avd_name="Fixture_AVD".into();
        app.next_visible_graphics=VisibleGraphics::Host;
        click_label(&mut app,&ctx,w,"Окно тормозит или не печатает?");
        click_label(&mut app,&ctx,w,"Открыть в режиме совместимости");
        assert!(matches!(calls.try_recv(),Ok(Work::Reconfigure(_,ref run,_)) if !run.headless && run.visible_graphics==VisibleGraphics::Software));
        assert_eq!(app.next_visible_graphics,VisibleGraphics::Host);
        assert!(calls.try_recv().is_err());
    }
    #[test]
    fn host_snapshot_is_opt_in_within_existing_troubleshooting_panel() {
        let w=420.;
        let mut app=LapApp::new();let ctx=egui::Context::default();design::configure(&ctx);ctx.style_mut(|s|s.animation_time=0.);
        let (work,calls)=mpsc::channel();app.worker=work;app.worker_join.take().unwrap().join().unwrap();
        app.setup=SetupState::Ready;app.emulator_path="fixture".into();app.avd_name="Fixture_AVD".into();
        let label="Замер нагрузки ПК";
        assert!(text_at(&portrait_frame(&mut app,&ctx,w,vec![]),label).is_none());
        click_label(&mut app,&ctx,w,"Окно тормозит или не печатает?");
        assert!(text_at(&portrait_frame(&mut app,&ctx,w,vec![]),label).is_some());
        click_label(&mut app,&ctx,w,"Окно тормозит или не печатает?");
        assert!(text_at(&portrait_frame(&mut app,&ctx,w,vec![]),label).is_none());
        assert!(calls.try_recv().is_err(),"collapse/reopen should never touch Android");
    }
    #[test]
    fn background_channel_status_can_be_checked_but_never_means_game_ready() {
        let w=420.;
        let mut app=LapApp::new();let ctx=egui::Context::default();design::configure(&ctx);ctx.style_mut(|s|s.animation_time=0.);
        let (work,calls)=mpsc::channel();app.worker=work;app.worker_join.take().unwrap().join().unwrap();
        app.setup=SetupState::Ready;app.emulator_path="fixture".into();app.avd_name="Fixture_AVD".into();
        let settings=app.launch_settings(true).unwrap();
        let runtime=RuntimeInfo{control:Arc::new(ManagedEmulator::new(settings.config()).unwrap()),settings,ready:true};
        app.tx.send(Event::Runtime(app.attempt,Some(runtime),true,None)).unwrap();
        portrait_frame(&mut app,&ctx,w,vec![]);
        assert!(app.status.contains("Загрузка Android ещё не проверена"));
        click_label(&mut app,&ctx,w,"Проверить состояние Android");
        let epoch=app.privacy.epoch();
        assert!(matches!(calls.try_recv(),Ok(Work::Status(e)) if e==epoch));
        app.tx.send(Event::Status(epoch.wrapping_add(1),"stale".into())).unwrap();
        portrait_frame(&mut app,&ctx,w,vec![]);assert!(!app.status.contains("stale"));
        app.tx.send(Event::Status(epoch,"Android подтвердил загрузку при проверке. Вход в Google и доступ к игре не проверены.".into())).unwrap();
        portrait_frame(&mut app,&ctx,w,vec![]);
        assert!(app.status.contains("доступ к игре не проверены"));
        assert!(calls.try_recv().is_err());
    }
    #[test]
    fn failed_launch_has_inline_retry_and_safe_diagnostic_on_main(){
        let mut app=LapApp::new();let ctx=egui::Context::default();design::configure(&ctx);
        let (work,calls)=mpsc::channel();app.worker=work;app.worker_join.take().unwrap().join().unwrap();
        app.setup=SetupState::Ready;app.emulator_path="fixture-sdk".into();app.avd_name="fixture-avd".into();app.last_launch_headless=Some(true);
        app.tx.send(Event::LaunchCheckFailed(app.attempt,"Включите компонент виртуализации Windows.".into(),Detail(DevEvent::AccelerationCheck,DevClass::Failed,None))).unwrap();
        let page=portrait_frame(&mut app,&ctx,360.,vec![]);
        assert!(text_at(&page,"Запустить Android снова").is_some()&&text_at(&page,"Копировать код сбоя").is_some());
        let pos=text_at(&page,"Копировать код сбоя").unwrap();let mut clipboard=Vec::new();
        for pressed in [true,false]{for cmd in portrait_frame(&mut app,&ctx,360.,vec![egui::Event::PointerMoved(pos),egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:Default::default()}]).platform_output.commands{if let egui::OutputCommand::CopyText(s)=cmd{clipboard.push(s);}}}
        assert_eq!(clipboard,[app.incident.summary(app.detail)]);assert!(!clipboard[0].contains("fixture"));
        click_label(&mut app,&ctx,360.,"Запустить Android снова");assert!(matches!(calls.try_recv(),Ok(Work::Reconfigure(_,settings,_)) if settings.headless));assert_eq!(app.tab as u8,Tab::Overview as u8);
    }
    #[test]
    fn installation_requires_license_and_waits_in_place(){
        let mut app=LapApp::new();let ctx=egui::Context::default();design::configure(&ctx);
        let (work,calls)=mpsc::channel();app.worker=work;app.worker_join.take().unwrap().join().unwrap();
        app.setup=SetupState::NeedInstall;app.java_found=true;app.setup_message="Не хватает обязательного компонента.".into();
        click_label(&mut app,&ctx,360.,"Подготовить Android");assert!(calls.try_recv().is_err());
        click_label(&mut app,&ctx,360.,"Принимаю условия SDK и разрешаю загрузку. Дополнительные лицензии подтвержу в официальной консоли.");
        click_label(&mut app,&ctx,360.,"Подготовить Android");assert!(matches!(calls.try_recv(),Ok(Work::Provision{approved:true,..})));assert!(app.setup==SetupState::Installing&&app.tab==Tab::Overview);
    }

    #[test]
    fn visible_screen_status_click_is_local_and_late_exit_retires_only_its_session() {
        let mut app = LapApp::new();
        let ctx = egui::Context::default(); design::configure(&ctx);
        let (work, calls) = mpsc::channel();
        app.worker = work;
        let settings = LaunchSettings { path: "unused".into(), avd: "Test_AVD".into(), grpc_port: 0, headless: false, visible_graphics: VisibleGraphics::Auto, avd_root: None };
        app.runtime = Some(RuntimeInfo { control: Arc::new(ManagedEmulator::new(settings.config()).unwrap()), settings, ready: true });
        let epoch = app.privacy.set(LOGIN);
        app.tab = Tab::Device;
        assert!(text_at(&portrait_frame(&mut app, &ctx, 414., vec![]), LOGIN_DONE).is_some());
        click_label(&mut app, &ctx, 414., "Проверить состояние Android");
        assert!(matches!(calls.try_recv().unwrap(), Work::VisibleStatus(e) if e == epoch));
        app.tx.send(Event::VisibleStatus(epoch, Some(VisibleProcessStatus::Running), None)).unwrap();
        app.drain_events(&ctx);
        assert!(app.status.contains("не проверены") && app.runtime.is_some());
        let next = app.privacy.set(LOGIN);
        app.tx.send(Event::VisibleStatus(epoch, Some(VisibleProcessStatus::Exited {launcher_exit_code: Some(23)}), None)).unwrap();
        app.drain_events(&ctx);
        assert!(app.runtime.is_some());
        app.tx.send(Event::VisibleStatus(next, Some(VisibleProcessStatus::Exited {launcher_exit_code: Some(23)}), None)).unwrap();
        app.drain_events(&ctx);
        assert!(app.runtime.is_none() && app.privacy.mode() == IDLE && app.setup_open);
        assert!(app.status.contains("23") && app.status.contains("Причина не определена"));
        assert_eq!(app.incident, Incident::VisibleSessionEnded);
        assert_eq!(app.detail,Some(Detail(DevEvent::VisibleStatus,DevClass::ExitObserved,Some(23))));
        assert!(calls.try_recv().is_err());
    }

    #[test]
    fn visible_worker_notices_missing_owned_process_without_click_or_guest_io() {
        let privacy = Arc::new(Privacy::default());
        let epoch = privacy.set(LOGIN);
        let settings = LaunchSettings { path: "unused".into(), avd: "Test_AVD".into(), grpc_port: 0, headless: false, visible_graphics: VisibleGraphics::Auto, avd_root: None };
        // A visible-only controller with no child left, not a guest boot fixture.
        let runtime = RuntimeInfo { control: Arc::new(ManagedEmulator::new(settings.config()).unwrap()), settings, ready: true };
        let (work, rx) = mpsc::channel();
        let (tx, events) = mpsc::channel();
        // Drain egui's initial paint requests, then simulate an unfocused,
        // idle companion waiting for a real worker event rather than a timer.
        let gui = egui::Context::default();
        for _ in 0..3 { let _ = gui.run(egui::RawInput::default(), |_| {}); }
        let (woke, wakeups) = mpsc::channel();
        gui.set_request_repaint_callback(move |_| { let _ = woke.send(()); });
        let worker = thread::spawn(move || run_emulator_worker(rx,tx,privacy,Arc::new(Mutex::new(None)),Some(runtime),Duration::from_millis(5),Some(gui)));
        let observed = events.recv_timeout(Duration::from_secs(3));
        assert!(matches!(observed,Ok(Event::VisibleStatus(id,Some(VisibleProcessStatus::NotRunning),None)) if id==epoch));
        work.send(Work::Shutdown).unwrap();
        worker.join().unwrap();
        assert!(wakeups.try_recv().is_ok(), "the terminal event must wake the companion window");
        assert!(events.try_recv().is_err(), "terminal event must only be reported once");
    }

    #[test]
    fn closed_login_recovers_in_place_with_the_right_primary_action() {
        for width in [360.,420.] { for code in [Some(1),Some(0),None] {
            let mut app=LapApp::new(); let ctx=egui::Context::default(); design::configure(&ctx);
            let (work,calls)=mpsc::channel(); app.worker=work; app.worker_join.take().unwrap().join().unwrap();
            app.setup=SetupState::Ready; app.emulator_path="fixture-sdk".into(); app.avd_name="fixture-avd".into();
            click_label(&mut app,&ctx,width,"Войти в Google");
            let (attempt,settings)=match calls.try_recv().unwrap(){Work::Reconfigure(attempt,settings,_)=>(attempt,settings),_=>panic!("expected visible launch")};
            assert!(!settings.headless);
            app.tx.send(Event::Runtime(attempt,Some(RuntimeInfo{control:Arc::new(ManagedEmulator::new(settings.config()).unwrap()),settings,ready:true}),true,None)).unwrap();
            let page=portrait_frame(&mut app,&ctx,width,vec![]);
            assert!(text_at(&page,LOGIN_DONE).is_some());
            // The same terminal event the ownership-only worker emits. No guest
            // input, screenshot or Google account is used or claimed here.
            app.tx.send(Event::VisibleStatus(app.privacy.epoch(),Some(VisibleProcessStatus::Exited{launcher_exit_code:code}),None)).unwrap();
            let page=portrait_frame(&mut app,&ctx,width,vec![]);
            assert!(app.runtime.is_none() && app.privacy.mode()==IDLE);
            let abnormal=code==Some(1);
            let action=if abnormal{"Повторить вход в Google"}else{"Запустить в фоне"};
            if abnormal {
                assert!(text_at(&page,"Запустить в фоне").is_none() && text_at(&page,"Подключить Telegram").is_none());
                let reason=text_at(&page,&app.status).expect("specific reason should be visible");
                assert!(reason.y < text_at(&page,action).unwrap().y, "show the reason BEFORE the retry button");
            }
            assert_eq!(text_at(&page,"Копировать код сбоя").is_some(),code!=Some(0),"do not show a failure banner on normal close");
            click_label(&mut app,&ctx,width,action);
            assert!(matches!(calls.try_recv(),Ok(Work::Reconfigure(_,settings,_)) if settings.headless!=abnormal));
            assert!(app.tab==Tab::Overview && app.bot_state==BotState::Stopped);
        } }
    }

    #[test]
    fn missing_launch_prerequisite_rechecks_sdk_instead_of_repeating_broken_launch() {
        for w in [360.,420.] {
            let mut app=LapApp::new(); let ctx=egui::Context::default(); design::configure(&ctx);
            let (work,calls)=mpsc::channel(); app.worker=work; app.worker_join.take().unwrap().join().unwrap();
            app.setup=SetupState::Ready; app.emulator_path="fixture-sdk".into(); app.avd_name="fixture-avd".into();
            click_label(&mut app,&ctx,w,"Войти в Google");
            assert!(matches!(calls.try_recv(),Ok(Work::Reconfigure(_,settings,_)) if !settings.headless));
            app.tx.send(Event::LaunchCheckFailed(app.attempt,"Не хватает компонента SDK.".into(),Detail(DevEvent::SdkPrerequisite,DevClass::SdkInvalid,None))).unwrap();
            let page=portrait_frame(&mut app,&ctx,w,vec![]);
            assert!(text_at(&page,"Повторить вход в Google").is_none());
            click_label(&mut app,&ctx,w,"Повторить проверку");
            assert!(matches!(calls.try_recv(),Ok(Work::DetectSetup)));
            assert!(calls.try_recv().is_err() && app.setup==SetupState::Checking && app.tab==Tab::Overview);
        }
    }

    #[test]
    fn diagnostic_ui_preserves_private_login_and_does_not_send_raw_device_text() {
        let mut app=LapApp::new();
        app.privacy.set(LOGIN);
        app.tx.send(Event::StartupFeedback(app.attempt,Incident::StopUnconfirmed,"Закройте официальное окно Android и повторите.".into())).unwrap();
        app.drain_events(&egui::Context::default());
        assert_eq!(app.privacy.mode(),LOGIN);
        assert!(app.status.contains("официальное окно"));
        assert_eq!(app.incident,Incident::StopUnconfirmed);
        assert_ne!(app.incident.summary(app.detail),app.status);
        assert_eq!(support_class("fake-secret-no-device-diagnosis"), DevClass::Unknown);
    }
    #[test]
    fn copied_detail_is_current_and_independent_of_log_folder() {
        let mut app=LapApp::new();
        app.dev=Arc::new(Mutex::new(None));
        let ctx=egui::Context::default();
        design::configure(&ctx);
        app.begin_attempt();
        let first=app.attempt;
        let failure=Detail(DevEvent::LaunchFinished,DevClass::ExitedEarly,Some(-7));
        app.tx.send(Event::Runtime(first,None,false,Some(failure))).unwrap();
        app.tx.send(Event::StartupFeedback(first,Incident::GoogleLoginLaunch,"private-fixture".into())).unwrap();
        app.drain_events(&ctx);
        // Click the same panel/button used by both Overview and Settings; inspect
        // egui's copy command, not the OS clipboard or any local log file.
        let mut frame=|events:Vec<egui::Event>| ctx.run(egui::RawInput {events,
            screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(414.,720.))),
            ..Default::default()},|ctx| {egui::CentralPanel::default().show(ctx,|ui|app.support_panel(ui));});
        let pos=text_at(&frame(vec![]),"Копировать код сбоя").unwrap();
        let mut copies=Vec::new();
        for pressed in [true,false] {
            for command in frame(vec![egui::Event::PointerMoved(pos),egui::Event::PointerButton {
                pos,button:egui::PointerButton::Primary,pressed,modifiers:Default::default()
            }]).platform_output.commands {
                if let egui::OutputCommand::CopyText(text)=command {copies.push(text);}
            }
        }
        assert_eq!(copies,[Incident::GoogleLoginLaunch.summary(Some(failure))]);
        assert!(copies[0].ends_with("stage=LaunchFinished\nclass=ExitedEarly\nexit=-7\n"));
        assert!(!copies[0].contains("private-fixture"));
        app.begin_attempt();
        app.tx.send(Event::Runtime(first,None,false,Some(failure))).unwrap();
        app.tx.send(Event::StartupFeedback(first,Incident::StopUnconfirmed,"stale".into())).unwrap();
        app.tx.send(Event::LaunchCheckFailed(first,"stale".into(),failure)).unwrap();
        app.drain_events(&ctx);
        assert_eq!((app.detail,app.incident),(None,Incident::NoIncident));
        assert!(!app.incident.summary(app.detail).contains("exit="));
    }

    #[test]
    fn setup_detected_intact_avd_with_missing_platform_tools_enters_repair() {
        let mut app=LapApp::new();app.busy=true;
        app.tx.send(Event::SetupDetected(Ok(ProvisionPlan{existing_runtime:None,java_home:None,
            managed_platform_tools_missing:true,managed_runtime_needs_repair:false,managed_sdk_root:std::path::PathBuf::new(),managed_avd_root:std::path::PathBuf::new()}),None)).unwrap();
        app.drain_events(&egui::Context::default());
        assert!(app.setup==SetupState::NeedInstall);assert!(!app.busy);assert!(app.runtime.is_none());
        assert!(app.setup_message.contains("Platform-Tools"));assert!(app.setup_message.contains("сохранит"));
        assert_eq!(support_class("emu_sdk_root"),DevClass::SdkInvalid);
        assert_eq!(support_class("emu_whpx_partition"),DevClass::HypervisorStartFailed);
    }
    #[test]
    fn damaged_owned_sdk_shows_repair_not_google_or_another_account() {
        let mut app=LapApp::new();let ctx=egui::Context::default();design::configure(&ctx);
        app.tx.send(Event::SetupDetected(Ok(ProvisionPlan{existing_runtime:None,java_home:None,
            managed_platform_tools_missing:false,managed_runtime_needs_repair:true,managed_sdk_root:PathBuf::new(),managed_avd_root:PathBuf::new()}),None)).unwrap();
        let page=portrait_frame(&mut app,&ctx,360.,vec![]);
        assert!(app.setup==SetupState::NeedInstall && app.runtime.is_none());
        assert!(app.setup_message.contains("без замены профиля"));
        assert!(text_at(&page,"Подготовить Android").is_some() && text_at(&page,"Войти в Google").is_none());
    }
    #[test]
    fn sdk_repair_is_the_same_single_local_click_path_with_consent() {
        for w in [360.,420.]{
            let mut app=LapApp::new();let ctx=egui::Context::default();design::configure(&ctx);
            let (work,calls)=mpsc::channel();app.worker=work;app.worker_join.take().unwrap().join().unwrap();
            app.busy=true;
            app.tx.send(Event::SetupDetected(Ok(ProvisionPlan{existing_runtime:None,java_home:Some(PathBuf::from("fixture-java")),
                managed_platform_tools_missing:true,managed_runtime_needs_repair:false,managed_sdk_root:PathBuf::new(),managed_avd_root:PathBuf::new()}),None)).unwrap();
            let page=portrait_frame(&mut app,&ctx,w,vec![]);
            assert!(app.setup==SetupState::NeedInstall && app.tab==Tab::Overview);
            assert!(app.setup_message.contains("Platform-Tools"));
            assert!(text_at(&page,"Подготовить Android").is_some() && text_at(&page,"Войти в Google").is_none());
            click_label(&mut app,&ctx,w,"Подготовить Android");assert!(calls.try_recv().is_err());
            click_label(&mut app,&ctx,w,"Принимаю условия SDK и разрешаю загрузку. Дополнительные лицензии подтвержу в официальной консоли.");
            click_label(&mut app,&ctx,w,"Подготовить Android");
            assert!(matches!(calls.try_recv(),Ok(Work::Provision{approved:true,..})));
            assert!(app.setup==SetupState::Installing&&app.tab==Tab::Overview);
        }
    }

    #[test]
    fn stop_and_exit_cancel_a_pending_launch_probe() {
        let mut app = LapApp::new();
        let launch = Arc::new(AtomicBool::new(false));
        app.launch_cancel = Some(launch.clone());
        app.request_stop_all();
        assert!(launch.load(Ordering::Acquire));
        let next = Arc::new(AtomicBool::new(false));
        app.launch_cancel = Some(next.clone());
        drop(app);
        assert!(next.load(Ordering::Acquire));
    }
    #[test]
    fn failed_launch_check_blocks_capture_and_shows_actionable_reason() {
        let mut app = LapApp::new();
        app.busy = true;
        app.privacy.set(TRANSITION);
        let reason = "Enable Windows Hypervisor Platform before retrying.";
        app.tx.send(Event::LaunchCheckFailed(app.attempt,reason.into(),Detail(DevEvent::AccelerationCheck,DevClass::Failed,None))).unwrap();
        app.drain_events(&egui::Context::default());
        assert!(!app.busy && app.runtime.is_none());
        assert_eq!(app.privacy.mode(), IDLE);
        assert!(app.status.contains(reason) && app.setup_message.contains(reason));
    }
    #[test]
    fn local_link_revoked_when_configured_allowlist_changes() {
        let mut app=LapApp::new();app.allowed="42".into();
        let route=app.link_ui.begin(app.local_session.as_deref(),parse_allowlist("42").unwrap()).unwrap();
        route.link_profile(42,"default").unwrap();
        app.bot_state=BotState::Running;app.privacy.set(REMOTE);
        let stop=Arc::new(AtomicBool::new(false));app.bot_stop=Some(stop.clone());
        app.allowed="43".into();
        let ctx=egui::Context::default();design::configure(&ctx);
        let _=ctx.run(egui::RawInput::default(),|ctx|{app.render(ctx);});
        assert!(stop.load(Ordering::SeqCst)&&app.bot_state==BotState::Stopping);
        assert!(route.linked_profile().unwrap().is_none()&&route.link_profile(42,"default").is_err());
    }
    #[test]
    fn direct_local_smoke_needs_no_token_or_device(){assert!(check_local());}
    #[test]
    fn local_gui_worker_operates_without_telegram_or_android(){
        let mut app=LapApp::new();assert!(app.token.is_empty()&&app.runtime.is_none()&&app.bot_state==BotState::Stopped);
        app.dispatch_local(LocalCommand::Execute(LocalAction::Planner(PlannerAction::CalcTime{minutes:60,bonus_percent:100})));
        let deadline=std::time::Instant::now()+Duration::from_secs(2);
        let ctx=egui::Context::default();
        while app.local_ui.busy && std::time::Instant::now()<deadline {app.drain_events(&ctx);thread::sleep(Duration::from_millis(5));}
        assert!(!app.local_ui.busy&&app.local_ui.result.contains("0 ч 30 мин"));
        assert!(app.token.is_empty()&&app.runtime.is_none()&&app.bot_state==BotState::Stopped);
    }
    #[test]
    fn avd_discovery_does_not_apply_results_for_another_path() {
        let mut app = LapApp::new();
        app.emulator_path = "current-sdk".into();
        app.busy = true;
        assert!(app.tx.send(Event::Avds(PathBuf::from("old-sdk"),None, Ok(vec!["Old_AVD".into()]))).is_ok());
        app.drain_events(&egui::Context::default());
        assert!(app.avd_choices.is_empty());
        assert!(app.avd_name.is_empty());
        assert!(app.tx.send(Event::Avds(PathBuf::from("current-sdk"),None, Ok(vec!["Current_AVD".into()]))).is_ok());
        app.drain_events(&egui::Context::default());
        assert_eq!(app.avd_choices, vec![String::from("Current_AVD")]);
        assert_eq!(app.avd_name, "Current_AVD");
        assert!(app.runtime.is_none());
    }
    #[test]
    fn telegram_setup_renders_typed_diagnostics_from_both_worker_events() {
        let ctx = egui::Context::default();
        design::configure(&ctx);
        for issue in [TelegramReceiverIssue::Conflict, TelegramReceiverIssue::Unauthorized,
                      TelegramReceiverIssue::Transport, TelegramReceiverIssue::RateLimited, TelegramReceiverIssue::Other] {
            for discovery in [false, true] {
                let mut app = LapApp::new();
                app.tab = Tab::Settings;
                app.token = "123:fake-redaction-sentinel".into();
                app.allowed = "17".into();
                if discovery {
                    app.busy = true;
                    app.pairing_stop = Some(Arc::new(AtomicBool::new(false)));
                    app.tx.send(Event::PairingFinished(PairingOutcome::Failed(issue))).unwrap();
                } else {
                    app.bot_state = BotState::Running;
                    app.privacy.set(REMOTE);
                    app.tx.send(Event::BotStopped(Err(issue))).unwrap();
                }
                let page = portrait_frame(&mut app, &ctx, 414., vec![]);
                assert!(text_at(&page, issue.hint_ru()).is_some(), "setup must show the diagnostic at the controls");
                assert_eq!(app.status, issue.hint_ru());
                assert_eq!(app.telegram_issue, Some(issue));
                assert_eq!(app.allowed, "17");
                assert_eq!(app.token, "123:fake-redaction-sentinel");
                assert!(app.pairing_id.is_none() && !app.busy && app.bot_state == BotState::Stopped);
                assert_eq!(app.privacy.mode(), IDLE);
            }
        }
        let untrusted = ControlError::new("a URL and token mentioning 409");
        assert_eq!(receiver_issue(untrusted.clone()), TelegramReceiverIssue::Other);
        assert!(matches!(pairing_outcome(Err(untrusted)), PairingOutcome::Failed(TelegramReceiverIssue::Other)));
    }

    #[test]
    fn user_stop_and_pairing_cancel_win_over_a_late_conflict() {
        let mut app = LapApp::new(); let ctx = egui::Context::default();
        app.bot_state = BotState::Running;
        app.bot_stop = Some(Arc::new(AtomicBool::new(false)));
        app.stop_bot_flag();
        app.tx.send(Event::BotStopped(Err(TelegramReceiverIssue::Conflict))).unwrap();
        app.drain_events(&ctx);
        assert_eq!(app.status, "Telegram остановлен."); assert_eq!(app.telegram_issue, None);
        app.pairing_stop = Some(Arc::new(AtomicBool::new(false)));
        app.cancel_pairing();
        app.tx.send(Event::PairingFinished(PairingOutcome::Failed(TelegramReceiverIssue::Conflict))).unwrap();
        app.drain_events(&ctx);
        assert_eq!(app.status, "Проверка ID отменена."); assert_eq!(app.telegram_issue, None);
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
        for mode in [IDLE, LOGIN, PREVIEW, TRANSITION, home_inspection::READ_HINT] {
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
    fn preview_selector_survives_scan_refresh_and_local_input_but_not_close() {
        use lap_field_guide::Focus;
        let mut app = LapApp::new();
        let (fake_tx, fake_rx) = mpsc::channel();
        app.worker = fake_tx; // Disconnect the real worker before touching any controls.
        app.worker_join.take().unwrap().join().unwrap();
        let ctx = egui::Context::default();
        design::configure(&ctx);
        ctx.style_mut(|s| s.animation_time = 0.0);
        let epoch = app.privacy.set(PREVIEW);
        let settings=LaunchSettings{path:PathBuf::from("fixture"),avd:"Fixture_AVD".into(),grpc_port:0,headless:true,visible_graphics:VisibleGraphics::Auto,avd_root:None};
        app.runtime=Some(RuntimeInfo{control:Arc::new(ManagedEmulator::new(settings.config()).unwrap()),settings,ready:true});

        // Render the actual device tab tall enough to reach the popup and button.
        let frame = |app: &mut LapApp, events| ctx.run(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(414., 1500.))),
            events, ..Default::default()
        }, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.device_view(ui, ctx));
        });
        let click = |app: &mut LapApp, label: &str| {
            let at = text_at(&frame(app, vec![]), label).unwrap_or_else(|| panic!("missing {label}"));
            for pressed in [true, false] {
                frame(app, vec![egui::Event::PointerMoved(at), egui::Event::PointerButton {
                    pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default()
                }]);
            }
        };
        let pixel = || PreviewPixels { width: 1, height: 1, rgba: vec![0, 0, 0, 255] };
        click(&mut app, "Распознавание экрана (без действий)");
        click(&mut app, "EN");
        for focus in [Focus::Grain, Focus::Timber] {
            let current = app.guide.focus.label();
            click(&mut app, current);
            click(&mut app, focus.label());
            assert_eq!(app.guide.focus, focus);
            click(&mut app, "Распознать игровой экран");
            assert!(matches!(fake_rx.try_recv(), Ok(Work::InspectGame(e, GameLanguage::English, f)) if e == epoch && f == focus));
            assert!(app.preview_busy && app.guide.focus == focus);
            if focus == Focus::Grain {
                app.tx.send(Event::GameFrame(epoch, Ok((pixel(), Ok(None))))).unwrap();
                app.drain_events(&ctx);
                assert!(app.display.is_some() && app.guide.result.is_some());
                app.request_frame();
                assert!(matches!(fake_rx.try_recv(), Ok(Work::Refresh(e)) if e == epoch));
                assert!(app.display.is_none() && app.guide.result.is_none() && app.guide.focus == focus);
                app.tx.send(Event::Frame(epoch, Ok(pixel()))).unwrap();
                app.drain_events(&ctx);
                app.local_action(Work::Key(epoch, ControlKey::Back));
                assert!(matches!(fake_rx.try_recv(), Ok(Work::Key(e, ControlKey::Back)) if e == epoch));
                app.tx.send(Event::LocalAction(epoch, true)).unwrap();
                app.drain_events(&ctx);
                assert!(app.guide.focus == focus && !app.preview_busy);
            }
        }
        // The outstanding Timber job must not repopulate the UI after closing or
        // after a new preview has opened. No Android device or account is used.
        app.close_preview();
        assert_eq!(app.guide.focus, Focus::Any);
        app.tx.send(Event::GameFrame(epoch, Ok((pixel(), Ok(None))))).unwrap();
        app.drain_events(&ctx);
        assert!(app.display.is_none() && app.guide.result.is_none() && !app.preview_busy);
        app.privacy.set(PREVIEW);
        app.tx.send(Event::GameFrame(epoch, Ok((pixel(), Ok(None))))).unwrap();
        app.drain_events(&ctx);
        assert!(app.display.is_none() && app.guide.result.is_none());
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

#[cfg(test)]
mod avd_source_tests;
