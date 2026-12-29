//! Interpret the SDK's `emulator -accel-check` stdout. Only the numeric
//! result is retained; localized/free-form text can contain host details.
use super::{err, ProvisionError};

pub(super) const MAX_REPORT: usize = 8192;

// Look for the same SDK helper that the launcher calls for -accel-check.
// Run it directly so cancellation/timeout can terminate the actual process,
// not just a launcher which has already handed the work to a second process.
pub(super) fn sdk_helper(path: &std::path::Path) -> Option<std::path::PathBuf> {
    use std::path::Component;
    #[cfg(windows)]
    {
        use std::path::Prefix;
        let Component::Prefix(prefix) = path.components().next()? else {
            return None;
        };
        if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) {
            return None;
        }
    }
    if !path.is_absolute()
        || path.components().any(|c| {
            matches!(c, Component::ParentDir | Component::CurDir)
                || matches!(c, Component::Normal(part) if part.to_string_lossy().contains(':'))
        })
    {
        return None;
    }
    let package = path.parent()?;
    let ancestors: Vec<_> = package.ancestors().collect();
    if !path.file_name()?.eq_ignore_ascii_case("emulator.exe")
        || !package.file_name()?.eq_ignore_ascii_case("emulator")
        || !ancestors.into_iter().rev().all(super::real_dir)
        || !super::real_file(path)
        || !super::multi::package_metadata_matches(&package.join("package.xml"), "emulator")
    {
        return None;
    }
    let helper = package.join("emulator-check.exe");
    super::real_file(&helper).then_some(helper)
}

// Keep the entire check off the UI thread, cap both output and elapsed time,
// and poll the same read/wait future so cancellation never loses its state.
pub(super) fn run(
    command: std::process::Command,
    cancel: &std::sync::atomic::AtomicBool,
    timeout: std::time::Duration,
) -> Result<(), ProvisionError> {
    use super::check_cancel;
    use std::time::{Duration, Instant};
    use tokio::io::AsyncReadExt;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| err("Could not create acceleration-check worker."))?;
    rt.block_on(async {
        check_cancel(cancel)?;
        let mut command = tokio::process::Command::from(command);
        let mut child = command.kill_on_drop(true).spawn().map_err(|_| err("Не удалось запустить проверку Android Emulator. Проверьте пакет в SDK Manager и повторите проверку."))?;
        let mut stdout = child.stdout.take().ok_or_else(|| err("Could not read acceleration-check output."))?.take(MAX_REPORT as u64 + 1);
        let mut run = Box::pin(async {
            let mut bytes = Vec::new();
            stdout.read_to_end(&mut bytes).await.map_err(|_| err("Could not read acceleration-check output."))?;
            if bytes.len() > MAX_REPORT { return Err(err("Слишком большой ответ проверки Android Emulator. Проверьте пакет в SDK Manager и повторите проверку.")); }
            let status = child.wait().await.map_err(|_| err("Could not check Android emulator acceleration."))?;
            check_cancel(cancel)?;
            evaluate(&bytes, status.code())
        });
        let deadline = Instant::now() + timeout;
        loop {
            check_cancel(cancel)?;
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() { return Err(err("Проверка Android Emulator не завершилась за отведённое время. Повторите проверку; это не подтверждает проблему с BIOS или Windows Hypervisor Platform.")); }
            // Poll the same future, retaining bytes and the owned child handle.
            if let Ok(result) = tokio::time::timeout(remaining.min(Duration::from_millis(100)), &mut run).await { return result; }
        }
    })
}

// AOSP android/emulator-check/main-emulator-check.cpp and the fixed
// AndroidCpuAcceleration enum in android/cpu_accelerator.h.
// AOSP emulator-check prints `accel:`, code, explanation, `accel`; the
// emulator launcher forwards its exit code. Accept surrounding launcher logs
// and non-UTF-8 explanations, but never a partial or contradictory frame.
fn code(report: &[u8]) -> Option<u8> {
    if report.len() > MAX_REPORT {
        return None;
    }
    let mut lines = report.split(|&b| b == b'\n').map(<[u8]>::trim_ascii);
    lines.by_ref().find(|line| *line == b"accel:")?;
    let number = lines.next()?;
    if number.is_empty() || !number.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let result = std::str::from_utf8(number).ok()?.parse().ok()?;
    // Explanations from some hypervisors contain embedded line breaks.
    let mut has_message = false;
    for line in lines.by_ref() {
        if line == b"accel:" {
            return None;
        }
        if line == b"accel" {
            return (has_message && !lines.any(|l| l == b"accel:")).then_some(result);
        }
        has_message |= !line.is_empty();
    }
    None
}

pub(super) fn evaluate(report: &[u8], exit: Option<i32>) -> Result<(), ProvisionError> {
    let status = code(report).filter(|n| Some(i32::from(*n)) == exit);
    match status {
        Some(0) => Ok(()),
        Some(9) => Err(err("Эмулятор сообщает, что виртуализация процессора выключена в BIOS/UEFI. Проверьте Intel VT-x или AMD SVM, перезагрузите ПК и повторите проверку.")),
        Some(6) => Err(err("Эмулятор не нашёл доступный гипервизор. Проверьте компонент Windows Hypervisor Platform в компонентах Windows, перезагрузите ПК после изменений и повторите проверку.")),
        Some(11) => Err(err("Эмулятору отказано в доступе к гипервизору. Проверьте разрешения или обратитесь к администратору; переустановка AVD не требуется.")),
        Some(_) => Err(err("Эмулятор сообщил, что аппаратное ускорение недоступно. Проверьте требования к Windows Hypervisor Platform по инструкции Android и повторите проверку; не удаляйте AVD.")),
        None => Err(err("Эмулятор не вернул подтверждённый результат проверки. Проверьте пакет Android Emulator в SDK Manager и повторите проверку; менять BIOS или удалять AVD на основании этого результата не нужно.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_complete_framed_success_not_a_keyword_or_a_specific_provider() {
        for report in [
            b"accel:\r\n0\r\nWHPX installed\r\naccel\r\n".as_slice(),
            b"info: launcher\naccel:\n0\nAEHD \x8e\naccel\ninfo: done",
            b"accel:\n0\nfirst line\nextra info\naccel",
        ] {
            assert!(evaluate(report, Some(0)).is_ok());
        }
    }

    #[test]
    fn truncated_duplicate_oversized_and_exit_mismatch_are_not_hardware_diagnoses() {
        let bad_output = evaluate(b"", Some(1)).unwrap_err();
        for report in [
            b"accel:\n0\n".as_slice(),
            b"accel:\n0\naccel",
            b"usable",
            b"accel:\n+0\nmessage\naccel",
            b"accel:\n256\nmessage\naccel",
            b"accel:\n0\nmsg\naccel\naccel:\n6\nmsg\naccel",
            b"accel:\n9\naccel:\n0\nmsg\naccel",
        ] {
            assert_eq!(evaluate(report, Some(0)), Err(bad_output.clone()));
        }
        let success = b"accel:\n0\nmsg\naccel";
        assert_eq!(evaluate(success, Some(1)), Err(bad_output.clone()));
        assert_eq!(evaluate(success, None), Err(bad_output.clone()));
        let mut too_big = success.to_vec();
        too_big.resize(MAX_REPORT + 1, b' ');
        assert_eq!(evaluate(&too_big, Some(0)), Err(bad_output));
    }

    #[test]
    fn failure_uses_the_matching_numeric_reason_not_free_form_host_details() {
        for (code, expected) in [
            (6, "Windows Hypervisor Platform"),
            (9, "VT-x"),
            (11, "доступе"),
            (42, "недоступно"),
        ] {
            let report = format!("log\naccel:\n{code}\nPRIVATE-HOST installed and usable\naccel\n");
            let message = evaluate(report.as_bytes(), Some(code))
                .unwrap_err()
                .to_string();
            assert!(message.contains(expected));
            assert!(!message.contains("PRIVATE-HOST"));
            assert!(evaluate(report.as_bytes(), Some(0)).is_err());
        }
    }
}

#[cfg(test)]
mod worker_tests {
    use super::*;
    use std::fs;
    use std::io::Write;
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    #[test]
    fn validates_exact_sdk_layout_without_running_files() {
        let temp = tempfile::tempdir().unwrap();
        let package = temp.path().join("emulator");
        fs::create_dir(&package).unwrap();
        let exe = package.join("emulator.exe");
        let helper = package.join("emulator-check.exe");
        let metadata = package.join("package.xml");
        fs::write(&exe, b"not executable").unwrap();
        fs::write(
            &metadata,
            b"<repository><localPackage path='emulator'/></repository>",
        )
        .unwrap();
        assert_eq!(sdk_helper(&exe), None);
        fs::write(&helper, b"not executable").unwrap();
        assert_eq!(sdk_helper(&exe), Some(helper.clone()));
        for bad in [
            Path::new("emulator.exe"),
            &helper,
            &package.join("../emulator/emulator.exe"),
        ] {
            assert_eq!(sdk_helper(bad), None);
        }
        #[cfg(unix)]
        {
            let alias = temp.path().join("alias");
            std::os::unix::fs::symlink(temp.path(), &alias).unwrap();
            assert_eq!(sdk_helper(&alias.join("emulator/emulator.exe")), None);
        }
        fs::write(
            metadata,
            b"<repository><localPackage path='wrong'/></repository>",
        )
        .unwrap();
        assert_eq!(sdk_helper(&exe), None);
    }

    // Run this test binary in an isolated child to exercise the exact stdout,
    // deadline and cancellation paths. Never invoke a real SDK or emulator.
    #[test]
    fn fixture_child() {
        let Ok(mode) = std::env::var("LAP_TEST_PROBE_FIXTURE") else {
            return;
        };
        let code = match mode.as_str() {
            "ok" => 0,
            "denied" => 11,
            "flood" => {
                println!("{}", "x".repeat(MAX_REPORT + 1));
                0
            }
            "stall" => {
                std::thread::sleep(Duration::from_secs(10));
                0
            }
            _ => panic!("unknown fixture"),
        };
        println!("\naccel:\n{code}\nPRIVATE-HOST fixture\naccel");
        std::io::stdout().flush().unwrap();
        std::process::exit(code);
    }

    fn fixture_command(mode: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "acceleration::worker_tests::fixture_child",
                "--nocapture",
            ])
            .env("LAP_TEST_PROBE_FIXTURE", mode)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        command
    }

    #[test]
    fn worker_handles_owned_fixture_success_failure_and_flood() {
        let stop = AtomicBool::new(false);
        let limit = Duration::from_secs(5);
        run(fixture_command("ok"), &stop, limit).unwrap();
        let denied = run(fixture_command("denied"), &stop, limit)
            .unwrap_err()
            .to_string();
        assert!(denied.contains("доступе") && !denied.contains("PRIVATE-HOST"));
        assert!(run(fixture_command("flood"), &stop, limit)
            .unwrap_err()
            .to_string()
            .contains("большой"));
    }

    #[test]
    fn worker_stops_a_stalled_check_on_timeout_or_cancellation() {
        let stop = AtomicBool::new(false);
        let failure = run(fixture_command("stall"), &stop, Duration::from_millis(100)).unwrap_err();
        assert!(failure.to_string().contains("отведённое время"));
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(100));
                stop.store(true, std::sync::atomic::Ordering::Release);
            });
            let failure = run(fixture_command("stall"), &stop, Duration::from_secs(5)).unwrap_err();
            assert_eq!(failure, super::super::check_cancel(&stop).unwrap_err());
        });
    }
}
