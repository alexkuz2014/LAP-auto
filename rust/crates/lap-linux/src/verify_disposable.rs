//! Explicit local health check; only the reserved, marked disposable AVD.
use super::{install_cancellation,Control,EmulatorConfig,ManagedEmulator};
use std::fs;
use std::io::Read;
use std::path::{Path,PathBuf};
use std::process::ExitCode;
use std::sync::atomic::Ordering;
use std::time::{Duration,Instant};

const NAME: &str = "LAP_Smoke";
const MARKER: &[u8] = b"LAP_Smoke\n";
const USAGE: &str = "--verify-disposable-android /абсолютный/Android/Sdk /абсолютная/папка/тестовых-AVD";

fn bounded_file(path:&Path,limit:u64)->Result<Vec<u8>,()> {
    let m=fs::symlink_metadata(path).map_err(|_|())?;
    if !m.file_type().is_file() || m.len()>limit {return Err(());}
    let mut bytes=Vec::new();
    fs::File::open(path).map_err(|_|())?.take(limit+1).read_to_end(&mut bytes).map_err(|_|())?;
    if bytes.len() as u64>limit {return Err(());} Ok(bytes)
}
fn config(args:&[String])->Result<EmulatorConfig,&'static str>{
    let [sdk,root]=args else {return Err(USAGE);};
    let (sdk,root)=(Path::new(sdk),Path::new(root));
    if !sdk.is_absolute() || !root.is_absolute(){return Err(USAGE);}
    let sdk=sdk.canonicalize().map_err(|_|"Папка Android SDK недоступна.")?;
    let root=root.canonicalize().map_err(|_|"Тестовая папка AVD недоступна.")?;
    if bounded_file(&root.join(".lap-disposable-boot"),64).as_deref()!=Ok(MARKER){
        return Err("Для проверки нужна отдельная папка тестового AVD LAP_Smoke с меткой .lap-disposable-boot. Основной профиль не используется.");
    }
    let dir=root.join("LAP_Smoke.avd");
    if dir.canonicalize().ok().as_deref()!=Some(dir.as_path()) || !dir.is_dir(){
        return Err("Тестовая папка должна содержать собственный каталог LAP_Smoke.avd без перенаправления.");
    }
    let ini=bounded_file(&root.join("LAP_Smoke.ini"),16*1024).map_err(|_|"Не найдена обычная регистрация тестового AVD.")?;
    let text=std::str::from_utf8(&ini).map_err(|_|"Некорректная регистрация тестового AVD.")?;
    let mut paths=text.lines().filter_map(|line|line.trim().strip_prefix("path="));
    if paths.next().map(PathBuf::from).as_deref()!=Some(dir.as_path()) || paths.next().is_some(){
        return Err("LAP_Smoke.ini должен указывать точно на LAP_Smoke.avd в выбранной тестовой папке.");
    }
    let executable=sdk.join("emulator/emulator");
    if !executable.is_file() || !executable.canonicalize().is_ok_and(|p|p.starts_with(&sdk)){
        return Err("В выбранном SDK нет собственного официального исполняемого файла emulator.");
    }
    Ok(EmulatorConfig{emulator_path:executable,avd_name:NAME.into(),avd_root:Some(root),grpc_port:0,headless:true})
}
pub(super) fn run(args:&[String])->ExitCode{
    let cfg=match config(args){Ok(c)=>c,Err(e)=>{eprintln!("{e}");return ExitCode::from(2);}};
    let controller=match ManagedEmulator::new(cfg){Ok(c)=>c,Err(_)=>return ExitCode::FAILURE};
    let (stop,_)=match install_cancellation(){Ok(x)=>x,Err(e)=>return e};
    println!("Проверяю только тестовый LAP_Smoke. Запуск и штатная остановка могут изменить его данные. Без Telegram, захвата экрана и входа в аккаунт.");
    if let Err(e)=controller.start(){eprintln!("Android не запущен: {}",e.message());return ExitCode::FAILURE;}
    let deadline=Instant::now()+Duration::from_secs(240);
    let result=loop{
        if stop.load(Ordering::Acquire){break Err("Проверка отменена; готовность не подтверждена.");}
        match controller.status().as_deref() {
            Ok("ready")=>break Ok(()),
            Ok("booting") if Instant::now()<deadline=>std::thread::sleep(Duration::from_secs(1)),
            Ok("booting")=>break Err("Android не подтвердил загрузку за 240 секунд."),
            _=>break Err("Не удалось подтвердить загрузку Android."),
        }
    };
    if controller.stop().is_err() || !matches!(controller.is_owned_running(),Ok(false)){
        eprintln!("Штатная остановка тестового сеанса не подтверждена.");return ExitCode::FAILURE;
    }
    match result{
        Ok(())=>{println!("OK: Android подтвердил загрузку через защищённый локальный канал. Тестовый процесс остановлен.");ExitCode::SUCCESS}
        Err(e)=>{eprintln!("{e} Тестовый процесс остановлен.");ExitCode::FAILURE}
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test] fn missing_unsafe_or_normal_paths_fail_before_any_process_start(){
        assert!(config(&[]).is_err());
        assert!(config(&["sdk".into(),"avd".into()]).is_err());
        assert!(config(&["/".into(),"/".into()]).is_err());
    }
}
