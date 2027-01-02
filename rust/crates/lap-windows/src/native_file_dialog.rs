//! Explicit user-selected files in the native Windows dialog. No recent files
//! entry and no change to the working directory. Callers validate and open the
//! chosen file using their own type-specific, bounded local readers.
use std::path::PathBuf;
type Result<T> = std::result::Result<T, &'static str>;

enum DialogKind { Plan, Png }
#[cfg(windows)]
fn choose_file(kind: DialogKind, save_name: Option<&str>) -> Result<Option<PathBuf>> {
    use std::{ffi::OsString,mem::{size_of,zeroed},os::windows::ffi::OsStringExt};
    use windows_sys::Win32::UI::{Controls::Dialogs::*,Input::KeyboardAndMouse::GetActiveWindow};
    let mut buffer=vec![0u16;32768];
    if let Some(name)=save_name {for (to,from) in buffer.iter_mut().zip(name.encode_utf16()){*to=from;}}
    let (filter, ext, title) = match (kind, save_name) {
        (DialogKind::Png, None) => ("Снимок игры (*.png)\0*.png\0\0", "png\0", "Разобрать один игровой снимок\0"),
        (DialogKind::Png, Some(_)) => return Err("Игровой снимок можно только открыть."),
        (DialogKind::Plan, _) => ("Профиль LAP-auto (*.lapplan)\0*.lapplan\0\0", "lapplan\0",
            if save_name.is_some() {"Новый файл профиля LAP-auto\0"} else {"Проверка копии профиля LAP-auto\0"}),
    };
    let filter: Vec<u16> = filter.encode_utf16().collect();
    let ext: Vec<u16> = ext.encode_utf16().collect();
    let title: Vec<u16> = title.encode_utf16().collect();
    let mut data:OPENFILENAMEW=unsafe{zeroed()};
    data.lStructSize=size_of::<OPENFILENAMEW>() as u32;data.hwndOwner=unsafe{GetActiveWindow()};
    data.lpstrFilter=filter.as_ptr();data.lpstrFile=buffer.as_mut_ptr();data.nMaxFile=buffer.len() as u32;
    data.lpstrDefExt=ext.as_ptr();data.lpstrTitle=title.as_ptr();data.nFilterIndex=1;
    data.Flags=OFN_EXPLORER|OFN_NOCHANGEDIR|OFN_DONTADDTORECENT|OFN_HIDEREADONLY|OFN_PATHMUSTEXIST|OFN_NOTESTFILECREATE;
    let ok=if save_name.is_some(){unsafe{GetSaveFileNameW(&mut data)}} else {data.Flags|=OFN_FILEMUSTEXIST;unsafe{GetOpenFileNameW(&mut data)}};
    if ok==0{return if unsafe{CommDlgExtendedError()}==0{Ok(None)}else{Err("Не удалось открыть окно выбора файла.")}}
    let end=buffer.iter().position(|v|*v==0).ok_or("Не удалось прочитать выбранный путь.")?;
    Ok(Some(PathBuf::from(OsString::from_wide(&buffer[..end]))))
}
#[cfg(not(windows))]
fn choose_file(_:DialogKind, _:Option<&str>)->Result<Option<PathBuf>>{Err("Окно выбора файла доступно в приложении Windows.")}
pub(crate) fn choose_plan(save_name:Option<&str>)->Result<Option<PathBuf>>{choose_file(DialogKind::Plan, save_name)}
pub(crate) fn choose_png()->Result<Option<PathBuf>>{choose_file(DialogKind::Png, None)}
