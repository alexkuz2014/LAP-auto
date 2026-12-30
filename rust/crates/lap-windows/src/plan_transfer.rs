//! User-selected, portable profile copies. Not an autosave system.
//! Only a Windows dialog can choose paths in a production build.
use crate::design::{self, Icon};
use eframe::egui;
use lap_local::LocalSaas;
use lap_planner::{PortablePlan, MAX_TRANSFER_BYTES};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, &'static str>;
const READ_ERROR:&str="Не удалось прочитать обычный файл плана. Ничего не изменено.";
const WRITE_ERROR:&str="Не удалось создать новую копию. Выберите другое имя или папку.";
const FILE_ERROR:&str="Выберите обычный локальный файл с расширением .lapplan.";

#[derive(Default)]
pub(super) struct TransferUi {
    pending:Option<PortablePlan>, new_alias:String, message:String,
    #[cfg(test)] pub(super) picks:std::collections::VecDeque<Option<PathBuf>>,
}
impl TransferUi {
    pub(super) fn clear(&mut self){self.pending=None;self.new_alias.clear();self.message.clear();}
    fn pick(&mut self,save_name:Option<&str>)->Result<Option<PathBuf>> {
        #[cfg(test)] if let Some(next)=self.picks.pop_front(){return Ok(next);}
        choose(save_name)
    }
    pub(super) fn draw(&mut self,ui:&mut egui::Ui,session:Option<&LocalSaas>){
        design::title(ui,Icon::Planner,"Ручная копия профиля");
        design::muted(ui,"Файл содержит задачи и запасы одного профиля в открытом виде. Выберите свою папку, не общую. Напоминания, журнал и настройки не переносятся.");
        let Some(session)=session else{return};
        if design::action(ui,"Выгрузить активный профиль",Icon::Arrow,true,true).clicked(){
            self.pending=None;self.message.clear();
            let saved:Result<Option<String>>=(||{
                let (alias,bytes)=session.export_plan().map_err(|_|WRITE_ERROR)?;
                let Some(path)=self.pick(Some(&format!("LAP-{alias}.lapplan")))? else{return Ok(None)};
                write_new(&path,&bytes)?;Ok(Some(alias))
            })();
            self.message=match saved{Ok(Some(alias))=>format!("Копия профиля {alias} записана. Дальнейшие изменения в неё не попадут."),Ok(None)=>String::new(),Err(e)=>e.into()};
        }
        if design::action(ui,"Открыть файл для проверки",Icon::Search,false,true).clicked(){
            self.pending=None;self.message.clear();
            match self.pick(None).and_then(|path|path.map(|p|read_copy(&p)).transpose()){
                Ok(Some(plan))=>{self.new_alias=if plan.alias()=="default"{"restored".to_owned()}else{plan.alias().to_owned()};self.pending=Some(plan);},
                Ok(None)=>{},Err(e)=>self.message=e.into(),
            }
        }
        if let Some(plan)=&self.pending {
            ui.label(format!("В копии: {} · задач: {} · ресурсов: {}.",plan.alias(),plan.task_count(),plan.resource_count()));
            design::muted(ui,"Новое имя профиля (1–24 латинские буквы, цифры, - или _). Существующие профили не меняются.");
            ui.add(egui::TextEdit::singleline(&mut self.new_alias).char_limit(24).desired_width(ui.available_width()));
            if design::action(ui,"Создать и выбрать новый профиль",Icon::Check,true,!self.new_alias.is_empty()).clicked(){
                match session.import_plan(&self.new_alias,plan) {
                    Ok(())=>{self.message=format!("Профиль {} открыт в памяти. Исходный файл не изменён.",self.new_alias);self.pending=None;},
                    Err(e)=>self.message=e.message().to_string(),
                }
            } else if design::action(ui,"Отменить импорт",Icon::Close,false,true).clicked(){self.clear();}
        }
        if !self.message.is_empty(){ui.label(&self.message);}
    }
}

fn check_path(path:&Path)->Result<()> {
    if !path.is_absolute() || !path.extension().and_then(|s|s.to_str()).is_some_and(|s|s.eq_ignore_ascii_case("lapplan")){
        return Err(FILE_ERROR)
    }
    #[cfg(windows)] {
        use std::{os::windows::fs::MetadataExt,path::{Component,Prefix}};
        use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT,GetDriveTypeW};
        let Some(Component::Prefix(prefix))=path.components().next() else{return Err(FILE_ERROR)};
        let Prefix::Disk(letter)=prefix.kind() else{return Err(FILE_ERROR)};
        // Do not turn a file choice into a network request or read a device.
        let root=[letter as u16,58,92,0];let drive=unsafe{GetDriveTypeW(root.as_ptr())};
        if !matches!(drive,2|3){return Err(FILE_ERROR)} // removable / fixed
        for ancestor in path.ancestors(){
            if let Some(name)=ancestor.file_name() {
                let name=name.to_str().ok_or(FILE_ERROR)?;
                let stem=name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
                if name.contains(':')||name.ends_with(['.',' '])||matches!(stem.as_str(),"CON"|"PRN"|"AUX"|"NUL"|"CONIN$"|"CONOUT$") ||
                  (stem.starts_with("COM")||stem.starts_with("LPT"))&&stem[3..].chars().all(|c|c.is_ascii_digit()||matches!(c,'¹'|'²'|'³')){return Err(FILE_ERROR)}
            }
            match std::fs::symlink_metadata(ancestor){
                Ok(meta) if meta.file_attributes()&FILE_ATTRIBUTE_REPARSE_POINT!=0=>return Err(FILE_ERROR),
                Ok(_)=>{},Err(e) if e.kind()==std::io::ErrorKind::NotFound&&ancestor==path=>{},Err(_)=>return Err(FILE_ERROR),
            }
        }
    }
    Ok(())
}
fn write_new(path:&Path,bytes:&[u8])->Result<()> {
    check_path(path)?;
    if bytes.len()>MAX_TRANSFER_BYTES {return Err(WRITE_ERROR)}
    let mut tmp=tempfile::NamedTempFile::new_in(path.parent().ok_or(FILE_ERROR)?).map_err(|_|WRITE_ERROR)?;
    tmp.write_all(bytes).and_then(|()|tmp.as_file().sync_all()).map_err(|_|WRITE_ERROR)?;
    // No overwrite, even when a file appears while the picker is open.
    tmp.persist_noclobber(path).map_err(|_|WRITE_ERROR)?;
    Ok(())
}
fn read_copy(path:&Path)->Result<PortablePlan> {
    check_path(path)?;
    let mut options=std::fs::OpenOptions::new();options.read(true);
    #[cfg(windows)] {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file=options.open(path).map_err(|_|READ_ERROR)?;
    let meta=file.metadata().map_err(|_|READ_ERROR)?;
    if !meta.is_file() || meta.len()>MAX_TRANSFER_BYTES as u64 {return Err(READ_ERROR)}
    let mut bytes=Vec::new();
    file.take(MAX_TRANSFER_BYTES as u64+1).read_to_end(&mut bytes).map_err(|_|READ_ERROR)?;
    PortablePlan::read(&bytes).map_err(|_|"Неверный формат или содержимое профиля. Текущий план не изменён.")
}

#[cfg(windows)]
fn choose(save_name:Option<&str>)->Result<Option<PathBuf>>{
    use std::{ffi::OsString,mem::{size_of,zeroed},os::windows::ffi::OsStringExt};
    use windows_sys::Win32::UI::{Controls::Dialogs::*,Input::KeyboardAndMouse::GetActiveWindow};
    let mut buffer=vec![0u16;32768];
    if let Some(name)=save_name {for (to,from) in buffer.iter_mut().zip(name.encode_utf16()){*to=from;}}
    let filter:Vec<u16>="Профиль LAP-auto (*.lapplan)\0*.lapplan\0\0".encode_utf16().collect();
    let ext:Vec<u16>="lapplan\0".encode_utf16().collect();
    let title:Vec<u16>=if save_name.is_some(){"Новый файл профиля LAP-auto\0"}else{"Проверка копии профиля LAP-auto\0"}.encode_utf16().collect();
    let mut data:OPENFILENAMEW=unsafe{zeroed()};
    data.lStructSize=size_of::<OPENFILENAMEW>() as u32;data.hwndOwner=unsafe{GetActiveWindow()};
    data.lpstrFilter=filter.as_ptr();data.lpstrFile=buffer.as_mut_ptr();data.nMaxFile=buffer.len() as u32;
    data.lpstrDefExt=ext.as_ptr();data.lpstrTitle=title.as_ptr();data.nFilterIndex=1;
    data.Flags=OFN_EXPLORER|OFN_NOCHANGEDIR|OFN_DONTADDTORECENT|OFN_HIDEREADONLY|OFN_PATHMUSTEXIST|OFN_NOTESTFILECREATE;
    let ok=if save_name.is_some(){unsafe{GetSaveFileNameW(&mut data)}} else {data.Flags|=OFN_FILEMUSTEXIST;unsafe{GetOpenFileNameW(&mut data)}};
    if ok==0{return if unsafe{CommDlgExtendedError()}==0{Ok(None)}else{Err("Не удалось открыть окно выбора файла.")}}
    let end=buffer.iter().position(|v|*v==0).ok_or(FILE_ERROR)?;
    Ok(Some(PathBuf::from(OsString::from_wide(&buffer[..end]))))
}
#[cfg(not(windows))]
fn choose(_:Option<&str>)->Result<Option<PathBuf>>{Err("Окно выбора файла доступно в приложении Windows.")}
