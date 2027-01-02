mod config;
mod build_identity;
mod verify_disposable;
mod image_inspect;
mod tutorial_compare;

use std::io::{self, IsTerminal};
use std::process::ExitCode;
use std::{thread, time::Duration};
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};
use lap_core::{BotConfig, BotExtension, Control, ExtensionHub, run_bot_with_extension, run_planner_bot};
use lap_emulator::{EmulatorConfig, ManagedEmulator};

fn run() -> ExitCode {
    let args = match std::env::args_os().skip(1).map(|arg| arg.into_string()).collect::<Result<Vec<_>, _>>() {
        Ok(args) => args,
        Err(_) => { eprintln!("Неверная кодировка параметров. Используйте --help."); return ExitCode::from(2); }
    };
    // Identity compiled into the binary, never a runtime environment claim.
    if let Some(expected)=args.first().and_then(|s|s.strip_prefix("--check-build=")) {
        return if args.len()==1 && build_identity::matches(expected){ExitCode::SUCCESS}else{ExitCode::from(2)};
    }
    if args.first().is_some_and(|s|s=="--verify-disposable-android"){ return verify_disposable::run(&args[1..]); }
    if args.first().is_some_and(|s| s == "--compare-expedition") {
        return tutorial_compare::run_expedition(&args[1..]);
    }
    if args.first().is_some_and(|s| s == "--compare-tutorial") {
        return tutorial_compare::run(&args[1..]);
    }
    if args.first().is_some_and(|s| s == "--inspect-game-image") {
        return image_inspect::run(&args[1..]);
    }
    if args.first().is_some_and(|s|s=="--expedition"){
        let args:Vec<&str>=args[1..].iter().map(String::as_str).collect();
        return match lap_field_guide::expeditions::run(&args){
            Ok(result)=>{println!("{result}");ExitCode::SUCCESS}
            Err(help)=>{eprintln!("{help}");ExitCode::from(2)}
        };
    }
    if args.first().is_some_and(|s|s=="--event-overlap") {
        let args:Vec<_>=args[1..].iter().map(String::as_str).collect();
        return match lap_planner::event_window::compare(&args) {
            Ok(msg)=>{println!("{msg}");ExitCode::SUCCESS}
            Err(msg)=>{eprintln!("{msg}");ExitCode::from(2)}
        };
    }
    if args.first().is_some_and(|s|s=="--world-plan"){
        let args:Vec<&str>=args[1..].iter().map(String::as_str).collect();
        return match lap_field_guide::world_command::run(&args){
            Ok(result)=>{println!("{result}");ExitCode::SUCCESS}
            Err(help)=>{eprintln!("{help}");ExitCode::from(2)}
        };
    }
    if args.first().is_some_and(|s|s=="--demo-city-stock"){
        use lap_field_guide::city_stock_sim as stock;
        let reports=match args.get(1).map(String::as_str){
            Some("all") if args.len()==2=>stock::run_all(),
            Some("workshops") if args.len()==2=>stock::run_workshops(),
            Some(r) if args.len()==2 && stock::Resource::from_id(r).is_some()=>vec![stock::run_demo(stock::Resource::from_id(r).unwrap())],
            _=>{eprintln!("--demo-city-stock all|workshops|grain|timber|herb|antitoxin|cloth|gearstone");return ExitCode::from(2);}
        };
        println!("Только автономный стенд, без игрового аккаунта.");
        for r in &reports{println!("{}",r.summary_ru());}
        return if !reports.is_empty() && reports.iter().all(|r|r.verified()){ExitCode::SUCCESS}else{ExitCode::FAILURE};
    }
    let opts = match config::parse_args(args) {
        Ok(opts) => opts,
        Err(error) => { eprintln!("{error}"); return ExitCode::from(2); }
    };
    if opts.help { print!("{}", config::HELP); return ExitCode::SUCCESS; }
    if opts.version { println!("lap-auto-linux {}", env!("CARGO_PKG_VERSION")); return ExitCode::SUCCESS; }
    let check = opts.check;
    let mut settings = match config::load_settings(opts) {
        Ok(settings) => settings,
        Err(error) => { eprintln!("{error}"); return ExitCode::from(2); }
    };
    if check {
        if settings.planner_only { println!("OK: режим планировщика без Android; синтаксис проверен офлайн, токен и сеть не проверялись."); }
        else { println!("OK: синтаксис конфигурации проверен офлайн. Эмулятор, действительность токена, сеть и устройство не проверялись."); }
        return ExitCode::SUCCESS;
    }
    // A visible session is exclusively local. This branch cannot prompt for a
    // Telegram token, instantiate a planner, launch polling, or expose input/capture.
    if !settings.headless {
        let (cancelled, _delivery_gate) = match install_cancellation() {
            Ok(cancelled) => cancelled,
            Err(exit) => return exit,
        };
        return run_visible(EmulatorConfig {
            emulator_path: settings.emulator_path,
            avd_name: settings.avd_name,
            grpc_port: settings.grpc_port,
            headless: false,
            avd_root: None,
        }, cancelled);
    }
    let token = match settings.token.take() {
        Some(token) => token,
        None if io::stdin().is_terminal() => match rpassword::prompt_password("Токен Telegram-бота (ввод скрыт): ") {
            Ok(token) => token,
            Err(_) => { eprintln!("Не удалось безопасно прочитать токен."); return ExitCode::from(2); }
        },
        None => {
            eprintln!("В безоконной сессии задайте BOT_TOKEN через защищённое окружение или --config FILE с режимом 0600.");
            return ExitCode::from(2);
        }
    };
    if !config::validate_token(&token) {
        eprintln!("Неверный формат BOT_TOKEN.");
        return ExitCode::from(2);
    }
    let planner=match settings.planner_state.as_deref() {
        Some(path)=>match lap_planner::LocalPlanner::open(path) {
            Ok(value)=>value,
            Err(_)=>{eprintln!("Не удалось безопасно открыть локальное хранилище планировщика. Данные не заменены; проверьте путь и права.");return ExitCode::from(2);}
        },
        None=>lap_planner::LocalPlanner::default(),
    };
    if settings.planner_only {
        let extensions=Arc::new(ExtensionHub::new(vec![Arc::new(lap_field_guide::telegram::ResourceTools),Arc::new(planner),Arc::new(lap_reminders::LocalReminders::default())]));
        let (cancelled, _) = match install_cancellation(){Ok(pair)=>pair, Err(exit)=>return exit};
        println!("LAP-auto: Telegram-планировщик без Android, команд устройства и стороннего трекера. Для завершения Ctrl+C.");
        return finish_bot(run_planner_bot(BotConfig { token, allowed_user_ids: settings.allowed_user_ids }, cancelled, extensions));
    }
    let tracker=match settings.tracker_key.take() {
        Some(key)=>match lap_tracker::TrackerExtension::new(&key) {
            Ok(value)=>value,
            Err(_)=>{eprintln!("Не удалось настроить ключ стороннего трекера.");return ExitCode::from(2);}
        },
        None=>lap_tracker::TrackerExtension::disabled(),
    };
    let mut modules:Vec<Arc<dyn BotExtension>>=vec![Arc::new(lap_field_guide::telegram::ResourceTools),Arc::new(planner),Arc::new(tracker),Arc::new(lap_reminders::LocalReminders::default())];
    let (cancelled, delivery_gate) = match install_cancellation() {
        Ok(cancelled) => cancelled,
        Err(exit) => return exit,
    };
    let controller: Arc<dyn Control> = match ManagedEmulator::new(EmulatorConfig {
        emulator_path: settings.emulator_path,
        avd_name: settings.avd_name,
        grpc_port: settings.grpc_port,
        headless: true,
        avd_root: None,
    }) {
        Ok(emulator) => Arc::new(emulator),
        Err(_) => { eprintln!("Не удалось создать контроллер Android Emulator."); return ExitCode::from(1); }
    };
    if settings.start && !cancelled.load(Ordering::SeqCst) && controller.start().is_err() {
        eprintln!("Не удалось запустить управляемый Android Emulator. Проверьте SDK, имя AVD и виртуализацию.");
        let _ = controller.stop();
        return ExitCode::from(1);
    }
    // The visible/login branch returned earlier. This controller and owner set
    // are immutable for this hidden process, and the polling loop serializes
    // all device and extension operations (no start/stop during OCR).
    let frame_ctl = Arc::clone(&controller);
    let valid = Arc::clone(&cancelled);
    let leased = Arc::clone(&cancelled);
    if let Some(inspector) = lap_field_guide::telegram::InspectGame::new(
        &settings.allowed_user_ids,
        move || frame_ctl.screenshot().ok(),
        move || !valid.load(Ordering::Acquire),
        move |send: &mut dyn FnMut()| with_delivery_lease(&delivery_gate, &leased, send),
    ) {
        modules.push(Arc::new(inspector));
    }
    let extensions=Arc::new(ExtensionHub::new(modules));
    println!("LAP-auto: запуск Telegram-бота. Для завершения используйте Ctrl+C.");
    let result = if cancelled.load(Ordering::SeqCst) { Ok(()) } else {
        run_bot_with_extension(BotConfig { token, allowed_user_ids: settings.allowed_user_ids }, Arc::clone(&controller), Arc::clone(&cancelled), extensions)
    };
    // Only ManagedEmulator-owned children may be stopped; never target another process.
    // Its Drop implementation is an additional cleanup guard on normal unwind.
    if controller.stop().is_err() {
        eprintln!("Остановка контроллера не подтверждена; проверьте только принадлежащий запуску процесс.");
        return ExitCode::from(1);
    }
    finish_bot(result)
}

fn finish_bot(result:Result<(),lap_core::ControlError>)->ExitCode {
    if let Err(error) = result {
        let issue = error.telegram_receiver_issue().unwrap_or(lap_core::TelegramReceiverIssue::Other);
        eprintln!("{}", issue.hint_ru());
        return ExitCode::from(1);
    }
    println!("LAP-auto: завершено.");
    ExitCode::SUCCESS
}

fn with_delivery_lease(gate: &Mutex<()>, stop: &AtomicBool, send: &mut dyn FnMut()) {
    if let Ok(_lock) = gate.lock() {
        if !stop.load(Ordering::Acquire) { send(); }
    }
}

fn install_cancellation() -> Result<(Arc<AtomicBool>, Arc<Mutex<()>>), ExitCode> {
    let cancelled = Arc::new(AtomicBool::new(false));
    let gate = Arc::new(Mutex::new(()));
    let signal = Arc::clone(&cancelled);
    let close_gate = Arc::clone(&gate);
    // ctrlc runs its closure on a dedicated thread, not in an OS signal
    // handler. Prevent new sends, and drain any send that was already leased.
    if ctrlc::set_handler(move || {
        signal.store(true, Ordering::Release);
        drop(close_gate.lock());
    }).is_err() {
        eprintln!("Не удалось настроить обработку сигнала остановки.");
        return Err(ExitCode::from(1));
    }
    Ok((cancelled, gate))
}

/// Local official emulator window for manual login. No Telegram bot exists in
/// this process. Poll only the owned child handle, not the guest screen/status.
fn run_visible(config: EmulatorConfig, cancelled: Arc<AtomicBool>) -> ExitCode {
    let controller = match ManagedEmulator::new(config) {
        Ok(emulator) => emulator,
        Err(_) => {
            eprintln!("Не удалось создать контроллер Android Emulator.");
            return ExitCode::from(1);
        }
    };
    if cancelled.load(Ordering::SeqCst) { return ExitCode::SUCCESS; }
    println!("LAP-auto: локальный графический сеанс, Telegram отключён. Закройте окно Emulator или нажмите Ctrl+C.");
    if controller.start().is_err() {
        eprintln!("Не удалось запустить управляемый Android Emulator. Проверьте SDK, имя AVD, виртуализацию и графический сеанс.");
        let _ = controller.stop();
        return ExitCode::from(1);
    }
    let mut lifecycle_ok = true;
    while !cancelled.load(Ordering::SeqCst) {
        match controller.is_owned_running() {
            Ok(true) => thread::sleep(Duration::from_millis(250)),
            Ok(false) => break,
            Err(_) => {
                eprintln!("Не удалось проверить состояние принадлежащего этому сеансу процесса.");
                lifecycle_ok = false;
                break;
            }
        }
    }
    if controller.stop().is_err() {
        eprintln!("Остановка контроллера не подтверждена; проверьте только принадлежащий запуску процесс.");
        lifecycle_ok = false;
    }
    if lifecycle_ok {
        println!("LAP-auto: локальный сеанс завершён. Для Telegram запустите отдельно без --visible.");
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn main() -> ExitCode { run() }

#[cfg(test)]
mod lease_tests {
    use super::*;
    #[test]
    fn stopped_or_poisoned_scope_cannot_send_screen_info() {
        let gate = Mutex::new(());
        let stopped = AtomicBool::new(false);
        let mut calls = 0;
        with_delivery_lease(&gate, &stopped, &mut || calls+=1);
        stopped.store(true, Ordering::Release);
        with_delivery_lease(&gate, &stopped, &mut || calls+=1);
        assert_eq!(calls, 1);
        let _ = std::panic::catch_unwind(|| { let _guard = gate.lock().unwrap(); panic!("test"); });
        with_delivery_lease(&gate, &AtomicBool::new(false), &mut || calls+=1);
        assert_eq!(calls, 1);
    }
}
