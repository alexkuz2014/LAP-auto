//! Only the exact OCR built by this release job is eligible; no registry, PATH or editable manifests.
use std::path::PathBuf;

pub fn checked_paths() -> Option<(PathBuf, PathBuf)> {
    #[cfg(windows)]
    {
        let exe = local_input(std::env::current_exe().ok()?)?;
        let root = exe.parent()?.join("ocr");
        checked_at(&root, option_env!("LAP_BUNDLED_OCR_SHA256")?)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

// GetModuleFileNameW may return verbatim paths. Convert *only* a literal local
// drive prefix, preserving the original UTF-16. Never turn UNC or device namespaces
// into an executable location. Reparse and fixed-drive checks still apply downstream.
#[cfg(windows)]
pub(crate) fn local_input(path: PathBuf) -> Option<PathBuf> {
    use std::{
        ffi::OsString,
        os::windows::ffi::{OsStrExt, OsStringExt},
        path::{Component, Prefix},
    };
    let mut parts = path.components();
    let Component::Prefix(prefix) = parts.next()? else {
        return None;
    };
    if !matches!(parts.next(), Some(Component::RootDir)) {
        return None;
    }
    let v: Vec<u16> = path.as_os_str().encode_wide().collect();
    let offset = match prefix.kind() {
        Prefix::Disk(d) if d.is_ascii_alphabetic() => 0,
        Prefix::VerbatimDisk(d) if d.is_ascii_alphabetic() && v.starts_with(&[92, 92, 63, 92]) => 4,
        _ => return None,
    };
    let s = v.get(offset..)?;
    if s.len() < 4 || s[1] != 58 || s[2] != 92 || s.iter().any(|c| *c == 47) {
        return None;
    }
    for component in s[3..].split(|c| *c == 92) {
        if component.is_empty()
            || component == [46]
            || component == [46, 46]
            || component
                .iter()
                .any(|c| matches!(*c, 0..=31 | 34 | 42 | 58 | 60 | 62 | 63 | 124))
            || matches!(component.last(), Some(32 | 46))
        {
            return None;
        }
    }
    Some(OsString::from_wide(s).into())
}

#[cfg(any(windows, test))]
const ENG: &str = "7d4322bd2a7749724879683fc3912cb542f19906c83bcc1a52132556427170b2";
#[cfg(any(windows, test))]
const RUS: &str = "e16e5e036cce1d9ec2b00063cf8b54472625b9e14d893a169e2b0dedeb4df225";

#[cfg(any(windows, test))]
fn ordinary(p: &std::path::Path, dir: bool) -> bool {
    let Ok(m) = p.symlink_metadata() else {
        return false;
    };
    if m.is_symlink() || (dir && !m.is_dir()) || (!dir && !m.is_file()) {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT, including junctions, mounts and cloud placeholders.
        if m.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    true
}

#[cfg(any(windows, test))]
fn exact_dir(dir: &std::path::Path, expected: &[(&str, bool)]) -> bool {
    if !ordinary(dir, true) {
        return false;
    }
    let Ok(entries) = dir.read_dir() else {
        return false;
    };
    let mut count = 0;
    for entry in entries {
        let Ok(e) = entry else {
            return false;
        };
        let name = e.file_name();
        let Some(n) = name.to_str() else {
            return false;
        };
        let Some((_, is_dir)) = expected.iter().find(|(s, _)| *s == n) else {
            return false;
        };
        if !ordinary(&e.path(), *is_dir) {
            return false;
        }
        count += 1;
        if count > expected.len() {
            return false;
        }
    }
    count == expected.len()
}

#[cfg(any(windows, test))]
fn verified(p: &std::path::Path, expected: &str, cap: u64) -> bool {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    if expected.len() != 64
        || !expected.bytes().all(|c| c.is_ascii_hexdigit())
        || !ordinary(p, false)
    {
        return false;
    }
    let Ok(mut file) = std::fs::File::open(p) else {
        return false;
    };
    if !file
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() > 0 && m.len() <= cap)
    {
        return false;
    }
    let mut h = Sha256::new();
    let mut bytes = [0u8; 32 * 1024];
    let mut seen = 0u64;
    loop {
        match file.read(&mut bytes) {
            Ok(0) => break,
            Ok(n) => {
                seen += n as u64;
                if seen > cap {
                    return false;
                }
                h.update(&bytes[..n]);
            }
            Err(_) => return false,
        }
    }
    format!("{:x}", h.finalize()).eq_ignore_ascii_case(expected)
}

#[cfg(any(windows, test))]
fn checked_at(root: &std::path::Path, exe_hash: &str) -> Option<(PathBuf, PathBuf)> {
    if !root.is_absolute()
        || root.components().any(|c| {
            matches!(
                c,
                std::path::Component::CurDir | std::path::Component::ParentDir
            )
        })
    {
        return None;
    }
    if !root.ancestors().all(|p| ordinary(p, true)) {
        return None;
    }
    let data = root.join("tessdata");
    if !exact_dir(root, &[("tesseract.exe", false), ("tessdata", true)])
        || !exact_dir(
            &data,
            &[("eng.traineddata", false), ("rus.traineddata", false)],
        )
    {
        return None;
    }
    let exe = root.join("tesseract.exe");
    if !verified(&exe, exe_hash, 64 * 1024 * 1024)
        || !verified(&data.join("eng.traineddata"), ENG, 8 * 1024 * 1024)
        || !verified(&data.join("rus.traineddata"), RUS, 8 * 1024 * 1024)
    {
        return None;
    }
    Some((exe, data))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    fn root() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "lap-ocr-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir(&path).unwrap();
        path
    }
    #[cfg(windows)]
    #[test]
    fn local_prefix_only() {
        let plain = PathBuf::from(r"C:\Игры\LAP\lap-auto.exe");
        assert_eq!(local_input(plain.clone()), Some(plain.clone()));
        assert_eq!(
            local_input(PathBuf::from(r"\\?\C:\Игры\LAP\lap-auto.exe")),
            Some(plain)
        );
        for bad in [
            r"\\host\share\x.exe",
            r"\\?\UNC\host\share\x.exe",
            r"\\.\C:\x.exe",
            r"C:relative.exe",
            r"\\?\C:\a\..\x.exe",
        ] {
            assert!(local_input(PathBuf::from(bad)).is_none());
        }
    }
    #[test]
    fn unknown_sidecar_is_rejected() {
        let d = root();
        fs::write(d.join("tesseract.exe"), b"abc").unwrap();
        fs::create_dir(d.join("tessdata")).unwrap();
        let expected = [("tesseract.exe", false), ("tessdata", true)];
        assert!(exact_dir(&d, &expected));
        fs::write(d.join("replace.dll"), b"no").unwrap();
        assert!(!exact_dir(&d, &expected));
        assert!(checked_at(&d, "").is_none());
        fs::remove_dir_all(d).unwrap();
    }
    #[test]
    fn altered_file_wrong_size_or_nonhex_pin_fail() {
        let d = root();
        let p = d.join("tool");
        fs::write(&p, b"abc").unwrap();
        let h = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(verified(&p, h, 3));
        assert!(!verified(&p, h, 2));
        assert!(!verified(&p, "user-manifest", 4));
        fs::write(&p, b"abd").unwrap();
        assert!(!verified(&p, h, 3));
        fs::remove_dir_all(d).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn symlink_disallowed() {
        let d = root();
        let p = d.join("tool");
        fs::write(&p, b"abc").unwrap();
        std::os::unix::fs::symlink(&p, d.join("alias")).unwrap();
        assert!(!ordinary(&d.join("alias"), false));
        fs::remove_dir_all(d).unwrap();
    }
}
