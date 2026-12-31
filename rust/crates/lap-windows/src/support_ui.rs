//! Local diagnostics affordances. No log reading, generation, automatic sending,
//! or arbitrary user input. Paths come only from the caller's known log producer.
use crate::design::{self, Icon};
use eframe::egui;
use std::path::Path;

use crate::dev_log::{DevClass, DevEvent};

/// Closed schema. Never parse fields from log files or UI/error strings.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Detail(pub DevEvent, pub DevClass, pub Option<i32>);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Incident {
    #[default]
    NoIncident,
    GoogleLoginLaunch,
    AndroidLaunch,
    SdkSetup,
    EarlyExit,
    VisibleSessionEnded,
    StopUnconfirmed,
    Unknown,
}
impl Incident {
    pub fn code(self) -> &'static str {
        match self {
            Self::NoIncident => "NO_INCIDENT",
            Self::GoogleLoginLaunch => "GOOGLE_LOGIN_LAUNCH",
            Self::AndroidLaunch => "ANDROID_LAUNCH",
            Self::SdkSetup => "SDK_SETUP",
            Self::EarlyExit => "EARLY_EXIT",
            Self::VisibleSessionEnded => "VISIBLE_SESSION_ENDED",
            Self::StopUnconfirmed => "STOP_UNCONFIRMED",
            Self::Unknown => "UNKNOWN",
        }
    }

    fn caption(self) -> &'static str {
        match self {
            Self::NoIncident => "Сбой не зарегистрирован",
            Self::GoogleLoginLaunch => "Окно входа в Google не запустилось",
            Self::AndroidLaunch => "Запуск Android не подтверждён",
            Self::SdkSetup => "Сбой подготовки Android SDK",
            Self::EarlyExit => "Android завершился при запуске",
            Self::VisibleSessionEnded => "Видимый сеанс завершился после запуска, причина не определена",
            Self::StopUnconfirmed => "Остановка Android не подтверждена",
            Self::Unknown => "Сбой: причина не определена",
        }
    }

    /// The clipboard never receives a token, local path, account name, raw SDK
    /// output, Android screenshot, or backend error. No variable text arguments.
    pub(crate) fn summary(self, detail: Option<Detail>) -> String {
        let mut summary = format!(
            "LAP-auto {}\nbuild={}\nplatform={}\nincident={}\n",
            env!("CARGO_PKG_VERSION"),
            crate::dev_log::short_build_id(),
            std::env::consts::OS,
            self.code()
        );
        if let Some(Detail(stage, class, code)) = detail {
            summary.push_str(&format!("stage={}\nclass={}\n", stage.label(), class.label()));
            if let Some(n) = code { summary.push_str(&format!("exit={n}\n")); }
        }
        summary
    }
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feedback {
    #[default]
    None,
    FolderRequested,
    FolderUnavailable,
    SummaryCopied,
}
impl Feedback {
    fn caption(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::FolderRequested => Some("Запрошено открытие папки в Проводнике."),
            Self::FolderUnavailable => Some("Папка журналов недоступна."),
            Self::SummaryCopied => Some("Код сбоя в буфере обмена."),
        }
    }
}

/// Display actions only. The caller must pass the dedicated, app-owned log
/// directory, never a generic SDK/data directory or path parsed from an error.
pub fn draw(
    ui: &mut egui::Ui,
    log_dir: Option<&Path>,
    incident: Incident,
    detail: Option<Detail>,
    feedback: &mut Feedback,
) {
    design::card(ui, |ui| {
        design::title(ui, Icon::Alert, "Dev · диагностика");
        design::muted(ui, incident.caption());
        ui.label(egui::RichText::new(incident.code()).monospace().small());
        design::muted(ui, format!("Сборка: {}", crate::dev_log::short_build_id()));
        let can_open = cfg!(windows) && log_dir.is_some();
        if design::action(ui, "Папка журналов", Icon::Arrow, false, can_open).clicked()
        {
            *feedback = if log_dir.is_some_and(|path| open_log_folder(path)) {
                Feedback::FolderRequested
            } else {
                Feedback::FolderUnavailable
            };
        }
        if let Some(path)=log_dir {
            let beside_exe=std::env::current_exe().ok().and_then(|exe|exe.parent().map(|p|p.join("dev"))).is_some_and(|p|p==path);
            design::muted(ui,if beside_exe {"Папка dev рядом с lap-auto.exe"} else {"Папка %LOCALAPPDATA%\\LAP-auto\\dev"});
        }
        if !can_open {
            design::muted(ui, "Локальный журнал пока недоступен.");
        }
        if design::action(ui, "Копировать код сбоя", Icon::Copy, false, true).clicked()
        {
            ui.ctx().copy_text(incident.summary(detail));
            *feedback = Feedback::SummaryCopied;
        }
        if let Some(message) = feedback.caption() {
            design::muted(ui, message);
        }
        design::muted(ui, "Данные не отправляются автоматически. Не пересылайте необработанные журналы с личными данными.");
    });
}

#[cfg(windows)]
fn open_log_folder(path: &Path) -> bool {
    use std::ffi::c_void;
    use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};
    use std::path::{Component, Prefix};

    // Reject UNC shares, DOS devices, relative paths and mapped network drives.
    // Avoid following reparse points (including junctions) on the provided path.
    if !matches!(
        path.components().next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_))
    ) || !path.is_absolute()
        || path.parent().is_none()
    {
        return false;
    }
    if path
        .components()
        .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
    {
        return false;
    }
    let Some(root) = path.ancestors().last() else {
        return false;
    };
    let root: Vec<u16> = root.as_os_str().encode_wide().chain([0]).collect();
    if root[..root.len() - 1].contains(&0) {
        return false;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            hwnd: *mut c_void,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show: i32,
        ) -> *mut c_void;
    }

    // SAFETY: NUL-terminated drive root, live until call returns. Only
    // fixed local disks permitted; no shell action if OS can't verify drive.
    if unsafe { GetDriveTypeW(root.as_ptr()) } != 3 {
        return false;
    }
    for ancestor in path.ancestors() {
        let Ok(metadata) = std::fs::symlink_metadata(ancestor) else {
            return false;
        };
        if !metadata.is_dir()
            || metadata.file_type().is_symlink()
            || metadata.file_attributes() & 0x400 != 0
        {
            return false;
        }
    }

    let file: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    if file[..file.len() - 1].contains(&0) {
        return false;
    }
    let verb: Vec<u16> = "explore".encode_utf16().chain([0]).collect();
    // SAFETY: valid NUL-terminated UTF-16 buffers, live through the call.
    // Fixed "explore" verb on an existing local directory, no parameters,
    // shell command line, program execution request or credential strings.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
        )
    };
    (result as isize) > 32
}

#[cfg(not(windows))]
fn open_log_folder(_: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copied_incidents_only_contain_static_typed_codes() {
        let states = [
            Incident::NoIncident,
            Incident::GoogleLoginLaunch,
            Incident::AndroidLaunch,
            Incident::SdkSetup,
            Incident::EarlyExit,
            Incident::VisibleSessionEnded,
            Incident::StopUnconfirmed,
            Incident::Unknown,
        ];
        for state in states {
            let code = state.code();
            assert!(code.bytes().all(|b| b.is_ascii_uppercase() || b == b'_'));
            let summary = state.summary(None);
            let version = env!("CARGO_PKG_VERSION");
            assert_eq!(
                summary,
                format!(
                    "LAP-auto {version}\nbuild={}\nplatform={}\nincident={code}\n",
                    crate::dev_log::short_build_id(), std::env::consts::OS
                )
            );
            assert_eq!(summary.lines().count(), 4);
            let id=crate::dev_log::short_build_id();
            assert!(id=="unknown" || ((7..=8).contains(&id.len()) && id.bytes().all(|c|c.is_ascii_hexdigit())));
            assert!(!summary.contains('/') && !summary.contains('\\') && !summary.contains('@'));
        }
    }

    #[test]
    fn drawing_unavailable_logs_is_idle_and_does_not_copy() {
        let context = egui::Context::default();
        let mut feedback = Feedback::default();
        let output = context.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                draw(ui, None, Incident::GoogleLoginLaunch, None, &mut feedback);
            });
        });
        assert_eq!(feedback, Feedback::None);
        assert!(output.platform_output.commands.is_empty());
    }

    #[test]
    fn missing_or_nonlocal_folders_are_denied_without_launch() {
        assert!(!open_log_folder(Path::new("relative/logs")));
        #[cfg(windows)]
        {
            assert!(!open_log_folder(Path::new(r"\\server\share\logs")));
            assert!(!open_log_folder(Path::new(r"\\.\PhysicalDrive0")));
        }
    }
}
