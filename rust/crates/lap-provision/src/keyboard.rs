//! The official AVD keyboard setting, not a keyboard hook or text transport.
//! Read-only inspection has no side effects. Existing profiles are changed
//! only after an explicit local request; new app-created profiles are opted in.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ManagedKeyboardState { Unmanaged, Enabled, NeedsEnable, Unavailable }

const BAD: &str = "Не удалось безопасно проверить настройку клавиатуры Android.";
#[cfg(windows)]
const BUSY: &str = "Сначала закройте окно Android обычным способом. Настройка не менялась.";

/// None means enabled already. Keep every byte outside the selected value,
/// including line endings, comments and spacing. Reject ambiguous input.
fn change(text: &str) -> Result<Option<String>, ProvisionError> {
    if text.is_empty() || text.len() as u64 > MAX_METADATA || text.contains('\0') { return Err(err(BAD)); }
    let mut offset = 0;
    let mut seen = None;
    for line in text.split_inclusive('\n') {
        let raw = line.trim_end_matches(['\r','\n']);
        if let Some((key, value)) = raw.split_once('=') {
            if key.trim_start_matches('\u{feff}').trim() == "hw.keyboard" {
                let value = value.trim();
                let enabled = match value.to_ascii_lowercase().as_str() {
                    "yes" | "true" | "1" => true, "no" | "false" | "0" => false, _ => return Err(err(BAD)),
                };
                let pos = offset + (value.as_ptr() as usize - raw.as_ptr() as usize);
                if seen.replace((pos..pos+value.len(), enabled)).is_some() { return Err(err(BAD)); }
            }
        }
        offset += line.len();
    }
    let mut new = text.to_owned();
    match seen {
        Some((_, true)) => return Ok(None),
        Some((range, false)) => new.replace_range(range, "yes"),
        None => {
            let nl = if text.contains("\r\n") {"\r\n"} else {"\n"};
            if !new.ends_with('\n') { new.push_str(nl); }
            new.push_str("hw.keyboard=yes"); new.push_str(nl);
        }
    }
    if new.len() as u64 > MAX_METADATA { return Err(err(BAD)); }
    Ok(Some(new))
}
fn same_managed_path(actual:&Path,expected:&Path)->bool {
    if actual==expected{return true;}
    // The launcher verifies canonical Win32 paths; a fresh/UI-discovered
    // runtime can carry the ordinary drive form instead. Accept exactly
    // these two spellings, not junctions, arbitrary aliases, or UNC roots.
    #[cfg(windows)] {
        use std::path::{Component,Prefix};
        fn drive(c:Option<Component<'_>>)->Option<u8>{match c {Some(Component::Prefix(p))=>match p.kind(){Prefix::Disk(d)|Prefix::VerbatimDisk(d)=>Some(d.to_ascii_uppercase()),_=>None},_=>None}}
        let mut a=actual.components();let mut b=expected.components();
        let d=drive(a.next()); d.is_some() && d==drive(b.next()) && (a.eq(b) || fs::canonicalize(expected).ok().as_deref()==Some(actual))
    }
    #[cfg(not(windows))] {false}
}
fn is_selected(c: &ProvisionConfig, r: &ProvisionedRuntime) -> bool {
    r.avd_name == MANAGED_AVD && r.avd_root.as_deref().is_some_and(|p|same_managed_path(p,&c.avd_root))
        && same_managed_path(&r.emulator_path,&c.sdk_root.join("emulator").join(exe_name("emulator")))
}
fn exact_profile(c: &ProvisionConfig, r: &ProvisionedRuntime) -> Result<PathBuf, ProvisionError> {
    if !is_selected(c,r) {return Err(err(BAD));}
    let dir = c.avd_root.join(format!("{MANAGED_AVD}.avd"));
    if !dir.ancestors().all(real_dir) || !registered_image(&c.avd_root,MANAGED_AVD)
        .is_some_and(|p| p == Path::new(multi::IMAGE_RELATIVE)) { return Err(err(BAD)); }
    Ok(dir)
}
fn state(c: &ProvisionConfig, r: &ProvisionedRuntime) -> ManagedKeyboardState {
    if !is_selected(c,r) { return ManagedKeyboardState::Unmanaged; }
    let result = exact_profile(c,r).and_then(|dir| {
        let cfg = read_small(&dir.join("config.ini")).ok_or_else(||err(BAD))?;
        change(&cfg)
    });
    match result { Ok(None)=>ManagedKeyboardState::Enabled, Ok(Some(_))=>ManagedKeyboardState::NeedsEnable, Err(_)=>ManagedKeyboardState::Unavailable }
}
/// External Android Studio profiles are never edited or offered for repair.
pub fn managed_keyboard_state(r:&ProvisionedRuntime)->ManagedKeyboardState {
    let Ok(c) = ProvisionConfig::managed() else { return ManagedKeyboardState::Unavailable; };
    state(&c,r)
}
/// Mutates only a stopped, exactly identified app-owned profile and only
/// after explicit user approval; no network, guest access or userdata I/O.
pub fn enable_managed_keyboard(r:&ProvisionedRuntime)->Result<(),ProvisionError>{
    #[cfg(windows)] { native::enable(&ProvisionConfig::managed()?,r,false) }
    #[cfg(not(windows))] { let _=r; Err(err("Настройка доступна только на Windows.")) }
}
#[cfg(windows)] mod native;
#[cfg(windows)] pub(super) fn enable_fresh(c:&ProvisionConfig,r:&ProvisionedRuntime)->Result<(),ProvisionError>{native::enable(c,r,true)}
#[cfg(test)] mod tests;
