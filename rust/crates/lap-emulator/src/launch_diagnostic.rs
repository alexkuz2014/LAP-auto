//! Startup-only support diagnostics. Never retain or expose raw emulator text.
use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stage {
    Preflight,
    Spawn,
    Discovery,
    Auth,
    ProcessExit,
    VisibleStartup,
}
impl Stage {
    fn name(self) -> &'static str {
        match self {
            Self::Preflight => "preflight",
            Self::Spawn => "spawn",
            Self::Discovery => "private_discovery",
            Self::Auth => "auth",
            Self::ProcessExit => "process_exit",
            Self::VisibleStartup => "visible_liveness",
        }
    }
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reason {
    AvdMissing = 1,
    AvdBusy,
    Disk,
    Acceleration,
    Image,
    Graphics,
    UnsupportedOption,
    Dependency,
    SdkRoot,
    WhpxPartition,
}
impl Reason {
    fn from_byte(v: u8) -> Option<Self> {
        Some(match v {
            1 => Self::AvdMissing,
            2 => Self::AvdBusy,
            3 => Self::Disk,
            4 => Self::Acceleration,
            5 => Self::Image,
            6 => Self::Graphics,
            7 => Self::UnsupportedOption,
            8 => Self::Dependency,
            9 => Self::SdkRoot,
            10 => Self::WhpxPartition,
            _ => return None,
        })
    }
    fn code(self) -> &'static str {
        match self {
            Self::AvdMissing => "emu_avd_missing",
            Self::AvdBusy => "emu_avd_busy",
            Self::Disk => "emu_disk_space",
            Self::Acceleration => "emu_acceleration",
            Self::Image => "emu_system_image",
            Self::Graphics => "emu_graphics",
            Self::UnsupportedOption => "emu_unsupported_option",
            Self::Dependency => "emu_dependency",
            Self::SdkRoot => "emu_sdk_root",
            Self::WhpxPartition => "emu_whpx_partition",
        }
    }
    fn message(self) -> &'static str {
        match self {
        Self::AvdMissing=>"Android Emulator не нашёл выбранный AVD. Проверьте его регистрацию и каталог в SDK Manager.",
        Self::AvdBusy=>"Android Emulator сообщил, что этот AVD уже используется. Закройте его штатное окно, затем повторите запуск; не удаляйте данные.",
        Self::Disk=>"Android Emulator сообщил о нехватке свободного места. Освободите место на диске SDK и AVD.",
        Self::Acceleration=>"Android Emulator сообщил об отсутствии аппаратного ускорения. Проверьте Windows Hypervisor Platform и виртуализацию, затем повторите запуск.",
        Self::Image=>"Android Emulator не нашёл нужные файлы системного образа. Проверьте пакет образа в SDK Manager, не удаляя AVD.",
        Self::Graphics=>"Android Emulator сообщил о сбое графики или Qt. Проверьте драйвер видеокарты и пакет Android Emulator.",
        Self::UnsupportedOption=>"Android Emulator не поддерживает один из параметров запуска. Обновите официальный пакет; защищённый режим не отключён.",
        Self::WhpxPartition=>"Windows не смогла создать виртуальную машину Android через WHPX. Проверка ускорения может пройти до этого сбоя. На обычном ПК проверьте компонент Windows Hypervisor Platform и перезагрузите ПК после изменений. Если сама Windows работает в ВМ, проверьте у хоста поддержку вложенной виртуализации. Сбрасывать AVD не нужно.",
        Self::SdkRoot=>"Android Emulator не смог найти системный образ по выбранному SDK. Проверьте SDK и обязательный Platform-Tools; не удаляйте AVD.",
        Self::Dependency=>"Android Emulator завершился из-за отсутствующей или недоступной зависимости (код Windows). Проверьте официальный SDK и системные компоненты.",
    }
    }
}

/// Stable support code, operation stage and numeric **launcher** exit code;
/// no path, account, process ID, AVD name, credential or free-form tool output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartupOutput { Unavailable, Empty, Unclassified, Limited, Incomplete, Classified }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StartupDiagnostic {
    stage: Stage,
    reason: Option<Reason>,
    exit: Option<i32>,
    output: StartupOutput,
}
impl StartupDiagnostic {
    pub fn stage(self) -> &'static str {
        self.stage.name()
    }
    pub fn code(self) -> &'static str {
        self.reason.map(Reason::code).unwrap_or(match self.stage {
            Stage::Preflight => "emu_preflight",
            Stage::Spawn => "emu_spawn",
            Stage::Discovery => "emu_private_discovery",
            Stage::Auth => "emu_auth",
            Stage::ProcessExit => "emu_process_exit",
            Stage::VisibleStartup => "emu_visible_startup",
        })
    }
    pub fn message(self) -> &'static str {
        self.reason.map(Reason::message).unwrap_or(match self.stage {
        Stage::Preflight=>"Не пройдена проверка SDK или выбранного AVD перед запуском.",
        Stage::Spawn=>"Не удалось запустить принадлежащий приложению процесс Android Emulator.",
        Stage::Discovery=>"Эмулятор не предоставил защищённую регистрацию для управления. Проверьте совместимость официального пакета; данные AVD не нужно удалять.",
        Stage::Auth=>"Не подтверждена авторизация локального gRPC. Управление и захват экрана не включены.",
        Stage::ProcessExit=>"Android Emulator завершился при запуске. Причина по доступным данным не подтверждена.",
        Stage::VisibleStartup=>"Не удалось подтвердить принадлежащий приложению процесс видимого Android.",
    })
    }
    pub fn output_state(self)->StartupOutput{self.output}
    pub fn has_reason(self)->bool{self.reason.is_some()}
    pub fn exit_code(self) -> Option<i32> {
        self.exit
    }
    pub(super) fn new(stage: Stage, exit: Option<i32>, output: Option<&Capture>) -> Self {
        // These are documented Windows NTSTATUS codes for missing/invalid
        // image dependencies. Do not interpret arbitrary numeric exit values.
        let reason = output.and_then(Capture::reason).or_else(|| {
            if cfg!(windows)
                && exit.is_some_and(|v| matches!(v as u32, 0xc0000135 | 0xc000007b | 0xc0000142))
            {
                Some(Reason::Dependency)
            } else {
                None
            }
        });
        Self {
            stage,
            reason,
            exit,
            output: output.map_or(StartupOutput::Unavailable,Capture::output_state),
        }
    }
}

// Only recognize specific AOSP emulator error prefixes and known Qt failures.
// A substring elsewhere in arbitrary text is never a diagnosis. Output may
// contain private data: no allocation proportional to lines or stream length.
const MAX_LINE: usize = 2048;
const MAX_CLASSIFY: usize = 512 * 1024;
const CLASSIFY_WINDOW:Duration=Duration::from_secs(30);
// AOSP target/i386/whpx-all.c emits these two error_report formats when
// creating/setting up the actual VM partition. Never treat a generic WHPX
// mention, a passed acceleration probe or an unrelated HRESULT as this cause.
// A local SDK path and HRESULT may prefix/suffix the report: neither is retained.
fn whpx_partition_failure(line: &[u8]) -> bool {
    if line.len() < 8 { return false; }
    let (body, value) = line.split_at(line.len() - 8);
    if !value.iter().all(u8::is_ascii_hexdigit) { return false; }
    let Some(origin) = [b"WHPX: Failed to setup partition, hr=".as_slice(),
                        b"WHPX: Failed to create partition, hr="]
        .into_iter().find_map(|phrase| body.strip_suffix(phrase)) else { return false; };
    if origin.is_empty() { return true; }
    let Some(path) = origin.strip_suffix(b": ") else { return false; };
    let name = path.rsplit(|b| matches!(b,b'/'|b'\\')).next().unwrap_or_default();
    if ![b"qemu-system-x86_64.exe".as_slice(), b"qemu-system-x86_64-headless.exe"]
        .iter().any(|name_ok| name.eq_ignore_ascii_case(name_ok)) { return false; }
    if name == path { return true; }
    // Some official native stderr records decorate the executable with a log
    // context / use a non-DOS path spelling. Match the exact SDK backend
    // directory chain, not arbitrary text merely containing WHPX or QEMU.
    let mut parts = path.rsplit(|b| matches!(b,b'/'|b'\\'));
    let _basename = parts.next();
    if parts.next().is_some_and(|p|p.eq_ignore_ascii_case(b"windows-x86_64"))
        && parts.next().is_some_and(|p|p.eq_ignore_ascii_case(b"qemu"))
        && parts.next().is_some_and(|p|p.eq_ignore_ascii_case(b"emulator"))
    {return true;}
    let drive_path = path.strip_prefix(br"\\?\").unwrap_or(path);
    matches!(drive_path, [drive,b':',b'\\'|b'/',..] if drive.is_ascii_alphabetic())
        && !drive_path.iter().any(u8::is_ascii_control)
}
fn classify(line: &[u8]) -> Option<Reason> {
    let line = line.trim_ascii();
    let line = line.strip_prefix(b"emulator: ").unwrap_or(line);
    let line = [b"ERROR".as_slice(), b"FATAL", b"PANIC"]
        .into_iter()
        .find_map(|p| {
            let rest = line.strip_prefix(p)?.trim_ascii_start();
            rest.strip_prefix(b":")
                .or_else(|| rest.strip_prefix(b"|"))
                .map(<[u8]>::trim_ascii_start)
        })
        .unwrap_or(line);
    let line=line.strip_prefix(b"qt.qpa.plugin:").map(<[u8]>::trim_ascii_start).unwrap_or(line);
    if whpx_partition_failure(line) { return Some(Reason::WhpxPartition); }
    let patterns: &[(Reason, &[u8])] = &[
        // AOSP main-emulator.cpp APANIC branches when getAvdSystemPath fails.
        (Reason::SdkRoot,b"Cannot find AVD system path. Please define ANDROID_SDK_ROOT"),
        (Reason::SdkRoot,b"Broken AVD system path. Check your ANDROID_SDK_ROOT"),
        (Reason::AvdMissing, b"Unknown AVD name"),
        (
            Reason::AvdBusy,
            b"Running multiple emulators with the same AVD",
        ),
        (Reason::Disk, b"Not enough disk space to run AVD"),
        (
            Reason::Acceleration,
            b"x86_64 emulation currently requires hardware acceleration",
        ),
        (
            Reason::Acceleration,
            b"x86 emulation currently requires hardware acceleration",
        ),
        (
            Reason::Acceleration,
            b"CPU acceleration is not supported on this",
        ),
        (Reason::Image, b"Broken AVD system path"),
        (Reason::Image, b"Missing emulator engine program"),
        (Reason::Graphics, b"Could not load the Qt platform plugin"),
        (
            Reason::Graphics,
            b"This application failed to start because no Qt platform plugin",
        ),
        (Reason::Graphics, b"Failed to initialize Vulkan"),
        (
            Reason::UnsupportedOption,
            b"invalid command-line parameter:",
        ),
    ];
    patterns
        .iter()
        .find_map(|(reason, p)| line.starts_with(p).then_some(*reason))
}

// gfxstream host/FrameBuffer.cpp logs the initialized GL adapter as INFO
// "Graphics Adapter %s". Only a complete, exact recognized software marker
// is positive; generic "SwiftShader available", mode requests, vendor lines,
// unknown formats or arbitrary guest/host output are NOT evidence.
fn software_adapter_record(line: &[u8]) -> bool {
    let line=line.trim_ascii();
    let Some(rest)=line.strip_prefix(b"INFO") else {return false;};
    let Some(rest)=rest.trim_ascii_start().strip_prefix(b"|") else {return false;};
    rest.trim_ascii_start()==b"Graphics Adapter Android Emulator OpenGL ES Translator (Google SwiftShader)"
}

pub(super) struct Capture {
    software_adapter: AtomicBool,
    stopped: AtomicBool,
    complete: AtomicBool,
    reason: AtomicU8,
    seen: AtomicBool,
    limited: AtomicBool,
    deadline: Instant,
}
impl Default for Capture {
    fn default()->Self {Self{software_adapter:AtomicBool::new(false),stopped:AtomicBool::new(false),complete:AtomicBool::new(false),reason:AtomicU8::new(0),seen:AtomicBool::new(false),limited:AtomicBool::new(false),deadline:Instant::now()+CLASSIFY_WINDOW}}
}
impl Capture {
    pub(super) fn start(reader: impl Read + Send + 'static) -> std::io::Result<Arc<Self>> {
        let capture = Arc::new(Self::default());
        let observer = capture.clone();
        thread::Builder::new()
            .name("lap-emulator-log-filter".into())
            .spawn(move || observer.drain(reader))?;
        Ok(capture)
    }
    pub(super) fn stop_classifying(&self) {
        self.stopped.store(true, Ordering::Release)
    }
    pub(super) fn wait_for_drain(&self) {
        let deadline = Instant::now() + Duration::from_millis(200);
        while !self.complete.load(Ordering::Acquire) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
    }
    fn reason(&self) -> Option<Reason> {
        Reason::from_byte(self.reason.load(Ordering::Acquire))
    }
    fn output_state(&self)->StartupOutput {
        if self.reason().is_some(){StartupOutput::Classified}
        else if !self.complete.load(Ordering::Acquire){StartupOutput::Incomplete}
        else if !self.seen.load(Ordering::Acquire){StartupOutput::Empty}
        else if self.limited.load(Ordering::Acquire){StartupOutput::Limited}
        else{StartupOutput::Unclassified}
    }
    pub(super) fn software_adapter_observed(&self) -> bool {
        self.software_adapter.load(Ordering::Acquire)
    }
    fn observe(&self, line: &[u8]) {
        if software_adapter_record(line) { self.software_adapter.store(true, Ordering::Release); }
        if let Some(reason) = classify(line) {
            let _ =
                self.reason
                    .compare_exchange(0, reason as u8, Ordering::AcqRel, Ordering::Acquire);
        }
    }
    fn drain(&self, mut reader: impl Read) {
        let mut line = [0u8; MAX_LINE];
        let mut len = 0;
        let mut over = false;
        let mut budget = MAX_CLASSIFY;
        let mut chunk = [0u8; 4096];
        loop {
            let n = match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            // Continue draining after startup or budget exhaustion so logging
            // never blocks the guest, but ignore all post-start bytes.
            self.seen.store(true,Ordering::Release);
            if !self.stopped.load(Ordering::Acquire) && budget > 0 && Instant::now()<self.deadline {
                let take = n.min(budget);
                if take<n {self.limited.store(true,Ordering::Release);}
                budget -= take;
                for &b in &chunk[..take] {
                    if b == b'\n' {
                        if !over {
                            self.observe(&line[..len]);
                        }
                        line[..len].fill(0);
                        len = 0;
                        over = false;
                    } else if len < MAX_LINE && !over {
                        line[len] = b;
                        len += 1;
                    } else {
                        over = true;self.limited.store(true,Ordering::Release);
                    }
                }
            } else {
                if !self.stopped.load(Ordering::Acquire){self.limited.store(true,Ordering::Release);}
                if len>0 {line[..len].fill(0);len=0;over=true;}
            }
            chunk[..n].fill(0);
        }
        if !self.stopped.load(Ordering::Acquire) && budget > 0 && Instant::now()<self.deadline && !over && len > 0 {
            self.observe(&line[..len]);
        }
        line[..len].fill(0);
        self.complete.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_software_record_only_during_fresh_bounded_startup() {
        let marker = b"INFO    | Graphics Adapter Android Emulator OpenGL ES Translator (Google SwiftShader)\r\n";
        let capture = Capture::default();
        for other in [
            "INFO | -gpu swiftshader", "INFO | SwiftShader available",
            "INFO | Graphics Adapter Vendor Google SwiftShader",
            "INFO | Graphics Adapter private_NVIDIA_SwiftShader",
            "ERROR | Graphics Adapter Android Emulator OpenGL ES Translator (Google SwiftShader)",
            "INFO | Graphics Adapter Android Emulator OpenGL ES Translator (Google SwiftShader) PRIVATE",
            "guest: INFO | Graphics Adapter Android Emulator OpenGL ES Translator (Google SwiftShader)",
        ] {assert!(!software_adapter_record(other.as_bytes()));}
        assert!(!capture.software_adapter_observed());
        capture.drain(&marker[..]);
        assert!(capture.software_adapter_observed());
        // Different child invocation cannot inherit previous evidence.
        let other=Capture::default();
        other.drain(&b"INFO | GPU mode auto\n"[..]);
        assert!(!other.software_adapter_observed());
        other.stop_classifying();
        other.drain(&marker[..]);
        assert!(!other.software_adapter_observed());
        let mut expired=Capture::default();expired.deadline=Instant::now();
        expired.drain(&marker[..]);
        assert!(!expired.software_adapter_observed());
        let limited=Capture::default();
        let mut bytes=vec![b'a';MAX_CLASSIFY+1];bytes.extend(marker);
        limited.drain(bytes.as_slice());
        assert!(!limited.software_adapter_observed());
    }
    #[test]
    fn support_codes_are_fixed_and_never_contain_host_details() {
        for (text, code) in [
            ("ERROR | Unknown AVD name [SECRET_USER]", "emu_avd_missing"),
            ("PANIC: Broken AVD system path. Check your ANDROID_SDK_ROOT value [SECRET_USER]!", "emu_sdk_root"),
            ("PANIC: Cannot find AVD system path. Please define ANDROID_SDK_ROOT", "emu_sdk_root"),
            ("qt.qpa.plugin: Could not load the Qt platform plugin windows in PRIVATE", "emu_graphics"),
            (
                "emulator: ERROR: Not enough disk space to run AVD 'private'",
                "emu_disk_space",
            ),
            (
                "ERROR: Running multiple emulators with the same AVD PRIVATE",
                "emu_avd_busy",
            ),
            (
                "invalid command-line parameter: -FAKE_TOKEN",
                "emu_unsupported_option",
            ),
        ] {
            let capture = Capture::default();
            capture.drain(text.as_bytes());
            let diag = StartupDiagnostic::new(Stage::ProcessExit, Some(12), Some(&capture));
            assert_eq!(diag.code(), code);
            assert_eq!(diag.exit_code(), Some(12));
            assert!(!format!("{diag:?} {}", diag.message()).contains("SECRET_USER"));
            assert!(!diag.message().contains("PRIVATE"));
            assert!(!diag.message().contains("FAKE_TOKEN"));
        }
    }
    #[test]
    fn whpx_partition_is_specific_and_discards_native_details() {
        for line in [
            r"C:\PRIVATE\Android SDK\emulator\qemu\windows-x86_64\qemu-system-x86_64.exe: WHPX: Failed to setup partition, hr=80070057",
            r"\\?\C:\PRIVATE\emulator\qemu\windows-x86_64\qemu-system-x86_64-headless.exe: WHPX: Failed to setup partition, hr=c035001e",
            "ERROR | qemu-system-x86_64.exe: WHPX: Failed to create partition, hr=80004005",
            r"native-context /sdk/emulator/qemu/windows-x86_64/qemu-system-x86_64-headless.exe: WHPX: Failed to setup partition, hr=80070057",
            "WHPX: Failed to setup partition, hr=ABcd1234",
        ] {
            let capture=Capture::default();capture.drain(line.as_bytes());
            let diag=StartupDiagnostic::new(Stage::ProcessExit,Some(1),Some(&capture));
            assert_eq!(diag.code(),"emu_whpx_partition");
            assert!(diag.message().contains("WHPX"));
            assert!(!format!("{diag:?} {}",diag.message()).contains("PRIVATE"));
            assert!(!diag.message().contains("80070057"));
        }
        for line in [
            "WHPX installed and usable", "WHPX: Failed to setup partition",
            "some report: WHPX: Failed to setup partition, hr=80070057",
            "notes referencing qemu/qemu-system-x86_64.exe: WHPX: Failed to setup partition, hr=80070057",
            "WHPX: Failed to setup partition, hr=ZZZZZZZZ",
            "WHPX: Failed to setup partition, hr=80070057 PRIVATE",
            "WHPX: Failed to get virtual processor registers, hr=80070057",
        ] { assert_eq!(classify(line.as_bytes()),None, "unexpected WHPX classification"); }
    }
    #[test]
    fn unrelated_text_long_lines_and_post_boot_messages_are_not_diagnostics() {
        let capture = Capture::default();
        let mut bytes = vec![b'a'; MAX_LINE + 1];
        bytes.extend(
            b"\nprivate path contains Unknown AVD name\nINFO | Not enough disk space to run AVD\n",
        );
        capture.drain(bytes.as_slice());
        let diag = StartupDiagnostic::new(Stage::ProcessExit, Some(1), Some(&capture));
        assert_eq!(diag.code(), "emu_process_exit");
        capture.stop_classifying();
        capture.drain(&b"ERROR | Unknown AVD name secret\n"[..]);
        assert_eq!(capture.reason(), None);
        let capture = Capture::default();
        let mut flood = vec![b'a'; MAX_CLASSIFY + 1];
        flood.extend(b"\nERROR | Unknown AVD name secret\n");
        capture.drain(flood.as_slice());
        assert_eq!(capture.reason(), None);
    }
    #[test]
    fn asynchronous_double_stream_fixture_reader_completes() {
        let capture = Capture::start(std::io::Cursor::new(
            b"stdout: hello\nFATAL | Broken AVD system path: PRIVATE_HOME\n".to_vec(),
        ))
        .unwrap();
        capture.wait_for_drain();
        assert_eq!(capture.reason(), Some(Reason::Image));
    }
}

#[cfg(test)]
mod output_tests {use super::*;
    #[test] fn reports_only_bounded_capture_quality(){
        let empty=Capture::default();empty.drain(&b""[..]);assert_eq!(empty.output_state(),StartupOutput::Empty);
        let unknown=Capture::default();unknown.drain(&b"PRIVATE fixture noise"[..]);assert_eq!(unknown.output_state(),StartupOutput::Unclassified);
        let mut expired=Capture::default();expired.deadline=Instant::now();expired.drain(&b"PANIC: Cannot find AVD system path. Please define ANDROID_SDK_ROOT"[..]);assert_eq!(expired.reason(),None);assert_eq!(expired.output_state(),StartupOutput::Limited);
        let limited=Capture::default();limited.drain(vec![b'x';MAX_CLASSIFY+1].as_slice());assert_eq!(limited.output_state(),StartupOutput::Limited);
    }
}
