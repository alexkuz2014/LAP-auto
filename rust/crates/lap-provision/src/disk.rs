//! Read-only capacity of the managed Android destination. Never probe the
//! current directory (which could be on the portable EXE's drive).
use super::*;
use std::io::ErrorKind;
use std::path::Component;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManagedDiskSpace {
    /// Coarse label for local UI, never a username, volume name or UNC hostname.
    pub volume: String,
    /// Whole GiB available to this user under their quota, rounded down.
    pub available_gib: Option<u64>,
}

impl ManagedDiskSpace {
    /// Reject an unmeasured/low budget before creating any directories. An
    /// explicit manual value is used only if the capacity API is unavailable.
    pub fn check(&self, estimate_gib: u32, manual_gib: Option<u64>) -> Result<(), ProvisionError> {
        match self.available_gib.or(manual_gib) {
            None => Err(err("Не удалось измерить свободное место на диске Android. Проверьте этот диск и укажите значение вручную.")),
            Some(value) if value < u64::from(estimate_gib) => Err(err("На диске Android меньше свободного места, чем предусмотрено оценкой подготовки. Загрузка не начата.")),
            Some(_) => Ok(()),
        }
    }
}

fn existing_ancestor(path: &Path) -> Result<&Path, ProvisionError> {
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(err("Некорректный путь к диску Android."));
    }
    let mut existing = None;
    for ancestor in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        match fs::symlink_metadata(ancestor) {
            Ok(md) => {
                #[cfg(windows)]
                let redirected = {
                    use std::os::windows::fs::MetadataExt;
                    md.file_attributes() & 0x400 != 0
                };
                #[cfg(not(windows))]
                let redirected = false;
                if !md.is_dir() || md.file_type().is_symlink() || redirected {
                    return Err(err(
                        "Небезопасный путь к диску Android: обнаружена ссылка или не каталог.",
                    ));
                }
                existing = Some(ancestor);
            }
            Err(e) if e.kind() == ErrorKind::NotFound => break,
            Err(_) => {
                return Err(err(
                    "Невозможно проверить каталог Android. Проверьте доступ к диску.",
                ))
            }
        }
    }
    existing.ok_or_else(|| err("Не найден существующий каталог на диске Android."))
}

#[cfg(windows)]
fn volume_label(path: &Path) -> String {
    use std::path::Prefix;
    match path.components().next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) if letter.is_ascii_alphabetic() => {
                format!("{}:", char::from(letter.to_ascii_uppercase()))
            }
            Prefix::UNC(..) | Prefix::VerbatimUNC(..) => "сетевой том".into(),
            _ => "том Android".into(),
        },
        _ => "том Android".into(),
    }
}
#[cfg(not(windows))]
fn volume_label(_: &Path) -> String {
    "том Android".into()
}

fn probe_with(
    config: &ProvisionConfig,
    read_bytes: impl FnOnce(&Path) -> Option<u64>,
) -> Result<ManagedDiskSpace, ProvisionError> {
    super::multi::roots_structurally_managed(config)?;
    // Both destinations are direct siblings. Reject links/junctions anywhere
    // along either chain before relying on them sharing a volume.
    existing_ancestor(&config.sdk_root)?;
    let dir = existing_ancestor(&config.avd_root)?;
    Ok(ManagedDiskSpace {
        volume: volume_label(dir),
        available_gib: read_bytes(dir).map(|b| b >> 30),
    })
}

#[cfg(windows)]
fn available_bytes(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use winapi::um::fileapi::GetDiskFreeSpaceExW;
    let mut path: Vec<u16> = dir.as_os_str().encode_wide().collect();
    if path.contains(&0) {
        return None;
    }
    // UNC directories require a trailing backslash; local directories accept it.
    if path.last() != Some(&92) {
        path.push(92);
    }
    path.push(0);
    let mut bytes = std::mem::MaybeUninit::uninit();
    // SAFETY: NUL-terminated, nonempty absolute path; the first output holds
    // the bytes available to this caller. The other outputs are optional.
    unsafe {
        if GetDiskFreeSpaceExW(
            path.as_ptr(),
            bytes.as_mut_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        ) == 0
        {
            None
        } else {
            Some(*bytes.assume_init().QuadPart())
        }
    }
}
#[cfg(not(windows))]
fn available_bytes(_: &Path) -> Option<u64> {
    None
}

pub fn probe_managed_disk(config: &ProvisionConfig) -> Result<ManagedDiskSpace, ProvisionError> {
    probe_with(config, available_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config(base: &Path) -> ProvisionConfig {
        ProvisionConfig {
            sdk_root: base.join("sdk"),
            avd_root: base.join("avd"),
            java_home: None,
            review_licenses: false,
        }
    }

    #[test]
    fn missing_install_probes_destination_ancestor_not_exe_or_cwd_and_creates_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let destination = base.join("android-volume");
        fs::create_dir(&destination).unwrap();
        let exe_dir = base.join("portable-exe-volume");
        fs::create_dir(&exe_dir).unwrap();
        let c = config(&destination.join("LAP-auto"));
        let first = probe_with(&c, |dir| {
            assert_eq!(dir, destination);
            assert_ne!(dir, exe_dir);
            Some((34_u64 << 30) + 32)
        })
        .unwrap();
        assert_eq!(first.available_gib, Some(34));
        assert!(first.check(34, None).is_ok());
        let again = probe_with(&c, |_| Some((34_u64 << 30) - 1)).unwrap();
        assert!(again.check(34, Some(500)).is_err());
        assert!(!destination.join("LAP-auto").exists());
    }
    #[test]
    fn unknown_needs_manual_value_and_a_measured_quota_always_wins() {
        let temp = tempfile::tempdir().unwrap();
        let c = config(&temp.path().canonicalize().unwrap());
        let unknown = probe_with(&c, |_| None).unwrap();
        assert!(unknown.check(70, None).is_err());
        assert!(unknown.check(70, Some(69)).is_err());
        assert!(unknown.check(70, Some(70)).is_ok());
        let limited = probe_with(&c, |_| Some(10_u64 << 30)).unwrap();
        assert!(limited.check(70, Some(500)).is_err());
    }
    #[test]
    fn invalid_or_non_directory_ancestor_is_not_a_manual_override() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap().join("not-a-directory");
        fs::write(&base, b"keep this untouched").unwrap();
        assert!(probe_with(&config(&base.join("LAP-auto")), |_| panic!(
            "never probe unsafe paths"
        ))
        .is_err());
        assert_eq!(fs::read(base).unwrap(), b"keep this untouched");
    }
    #[cfg(unix)]
    #[test]
    fn symlinked_ancestor_is_refused_before_capacity_lookup() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let real = base.join("real");
        fs::create_dir(&real).unwrap();
        let link = base.join("linked");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(probe_with(&config(&link.join("missing")), |_| panic!()).is_err());
    }
    #[cfg(windows)]
    #[test]
    fn native_available_to_user_api_reads_new_destination_without_creating_it() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let c = config(&base.join("first-run"));
        let reading = probe_managed_disk(&c).unwrap();
        assert!(reading.available_gib.is_some());
        assert_eq!(reading.volume, volume_label(&base));
        assert!(!base.join("first-run").exists());
    }
}
