use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub const HELP: &str = "LAP-auto Linux (без ADB)\n\n\
Использование: lap-auto-linux [параметры]\n\
  --help                  Показать справку без доступа к устройству или сети\n\
  --inspect-game-image FILE.png en|ru [grain|timber|herb|antitoxin|cloth|gearstone|iron|expedition|tutorial]   Распознать один локальный игровой кадр без касаний, Android или Telegram\n\
  --compare-expedition BEFORE.png AFTER.png en|ru   Сопоставить наблюдения об экспедиции без игрового действия\n\
  --compare-tutorial BEFORE.png AFTER.png en|ru   Сравнить подсказки на двух игровых кадрах офлайн\n\
  --demo-city-stock all|workshops|grain|timber|herb|antitoxin|cloth|gearstone   Сбор выбранной продукции на локальном стенде\n\
  --expedition caravan|covert|gather|thieves ...   Стенд: караваны, операции, автосбор и воры\n\
  --event-overlap НАЧАЛОД КОНЕЦД НАЧАЛОБ КОНЕЦБ both|?   Окна событий, минуты от одного замера\n\
  --world-plan TYPE STOCK GOAL SITE LOAD STATUS SQUAD   Офлайн-расчёт похода, без отправки\n\
  --verify-disposable-android SDK_DIR TEST_AVD_DIR   Загрузить и остановить только помеченный тестовый LAP_Smoke без Telegram\n\
  --version               Версия приложения\n\
  --planner-only          Telegram-планировщик без SDK, AVD и команд устройства\n\
  --check-config          Офлайн-проверка синтаксиса (без токена, сети и эмулятора)\n\
  --config FILE           Явно выбранный локальный конфиг, файл владельца с режимом 0600\n\
  --emulator-path PATH    Путь к официальному Android Emulator\n\
  --avd-name NAME         Имя существующего AVD, без символа @\n\
  --grpc-port PORT        Ожидаемый локальный порт gRPC (0 — автообнаружение)\n\
  --allowed-user-ids IDS  Числовые Telegram user ID, через запятую\n\
  --start                 Запустить собственный экземпляр Emulator до работы бота\n\
  --visible               Отдельный локальный сеанс входа без Telegram (не с --start)\n\n\
BOT_TOKEN: переменная окружения, защищённый конфиг или скрытый ввод в терминале.\n\
Локальный --visible запускается без BOT_TOKEN и ALLOWED_USER_IDS; завершается при закрытии окна или Ctrl+C.\n\
Необязательно: TRACKER_API_KEY — ключ стороннего трекера (GET по запросу), PLANNER_STATE_PATH — абсолютный путь к локальному хранилищу.\n\
Не передавайте секреты в командной строке; флаг токена отсутствует.\n";

const FIELDS: [&str; 7] = ["BOT_TOKEN", "ALLOWED_USER_IDS", "EMULATOR_PATH", "AVD_NAME", "GRPC_PORT", "TRACKER_API_KEY", "PLANNER_STATE_PATH"];

#[derive(Default)]
pub struct Options {
    pub config: Option<PathBuf>,
    pub emulator_path: Option<String>,
    pub avd_name: Option<String>,
    pub grpc_port: Option<String>,
    pub allowed_user_ids: Option<String>,
    pub start: bool,
    pub visible: bool,
    pub planner_only: bool,
    pub check: bool,
    pub help: bool,
    pub version: bool,
}

// Do not implement Debug for types containing secret values.
pub struct Settings {
    pub token: Option<String>,
    pub tracker_key: Option<String>,
    pub planner_state: Option<PathBuf>,
    pub allowed_user_ids: BTreeSet<i64>,
    pub emulator_path: PathBuf,
    pub avd_name: String,
    pub grpc_port: u16,
    pub headless: bool,
    pub planner_only: bool,
    pub start: bool,
}

fn argument_value(iter: &mut impl Iterator<Item = String>) -> Result<String, String> {
    iter.next().filter(|v| !v.starts_with("--") && !v.is_empty())
        .ok_or_else(|| "Не задано значение параметра. Используйте --help.".into())
}

pub fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Options, String> {
    let mut opts = Options::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => opts.help = true,
            "--version" | "-V" => opts.version = true,
            "--check-config" => opts.check = true,
            "--start" => opts.start = true,
            "--visible" => opts.visible = true,
            "--planner-only" => opts.planner_only = true,
            "--config" => opts.config = Some(PathBuf::from(argument_value(&mut args)?)),
            "--emulator-path" => opts.emulator_path = Some(argument_value(&mut args)?),
            "--avd-name" => opts.avd_name = Some(argument_value(&mut args)?),
            "--grpc-port" => opts.grpc_port = Some(argument_value(&mut args)?),
            "--allowed-user-ids" => opts.allowed_user_ids = Some(argument_value(&mut args)?),
            // Do not echo unknown input: it might contain an accidental token.
            _ => return Err("Неизвестный параметр. Используйте --help. Токен в командной строке не принимается.".into()),
        }
    }
    if opts.planner_only && (opts.visible || opts.start || opts.emulator_path.is_some() || opts.avd_name.is_some() || opts.grpc_port.is_some()) {
        return Err("--planner-only несовместим с параметрами запуска и устройства: Android не используется.".into());
    }
    if opts.check && opts.start {
        return Err("--check-config несовместим с --start: проверка не запускает эмулятор.".into());
    }
    if opts.visible && opts.start {
        return Err("--visible несовместим с --start: локальный сеанс запускает эмулятор сам и не включает Telegram.".into());
    }
    if opts.visible && opts.allowed_user_ids.is_some() {
        return Err("--allowed-user-ids используется только в режиме Telegram, а не с --visible.".into());
    }
    Ok(opts)
}

#[cfg(unix)]
fn read_file(path: &Path) -> Result<BTreeMap<String, String>, String> {
    use std::fs::OpenOptions;
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    let file = OpenOptions::new().read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path).map_err(|_| "Не удалось открыть выбранный защищённый конфиг.".to_string())?;
    let meta = file.metadata().map_err(|_| "Не удалось проверить конфиг.".to_string())?;
    // geteuid has no safety preconditions. Never read credentials before this check.
    let uid = unsafe { libc::geteuid() };
    if !meta.is_file() || meta.uid() != uid || meta.mode() & 0o7777 != 0o600 || meta.len() > 65_536 {
        return Err("Конфиг должен быть обычным файлом текущего владельца, режим 0600, не более 64 КиБ.".into());
    }
    let mut text = String::new();
    file.take(65_537).read_to_string(&mut text).map_err(|_| "Не удалось прочитать конфиг UTF-8.".to_string())?;
    if text.len() > 65_536 { return Err("Конфиг превышает 64 КиБ.".into()); }
    parse_file(&text)
}

#[cfg(not(unix))]
fn read_file(_path: &Path) -> Result<BTreeMap<String, String>, String> {
    Err("Защищённый файловый конфиг этого CLI поддерживается только на Unix.".into())
}

fn parse_file(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut values = BTreeMap::new();
    for (index, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') { continue; }
        let (key, value) = line.split_once('=').ok_or_else(|| format!("Некорректная строка конфига {}.", index + 1))?;
        let key = key.trim();
        if !FIELDS.contains(&key) { return Err(format!("Неизвестное поле конфига в строке {}.", index + 1)); }
        let raw = value.trim();
        let value = match raw.chars().next() {
            Some(quote @ ('\'' | '"')) => {
                if raw.len() < 2 || !raw.ends_with(quote) { return Err(format!("Незакрытые кавычки в строке {}.", index + 1)); }
                &raw[1..raw.len()-1]
            }
            _ => raw,
        };
        if values.insert(key.to_string(), value.to_string()).is_some() {
            return Err(format!("Повторное поле в строке {}.", index + 1));
        }
    }
    Ok(values)
}

pub fn validate_token(token: &str) -> bool {
    let Some((id, secret)) = token.split_once(':') else { return false; };
    !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit())
        && (10..=256).contains(&secret.len())
        && secret.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn parse_ids(text: &str) -> Result<BTreeSet<i64>, String> {
    if text.trim().is_empty() { return Ok(BTreeSet::new()); }
    text.split(',').map(|s| {
        let s = s.trim();
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return Err("ALLOWED_USER_IDS: нужны числовые положительные Telegram user ID через запятую.".into());
        }
        s.parse::<i64>().ok().filter(|n| (1..=4_503_599_627_370_495).contains(n))
            .ok_or_else(|| "ALLOWED_USER_IDS: ID вне допустимого диапазона.".into())
    }).collect()
}

fn safe_avd(name: &str) -> bool {
    !name.is_empty() && name.len() <= 128
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

fn optional_extensions(values: &mut BTreeMap<String,String>, visible:bool) -> Result<(Option<String>,Option<PathBuf>),String> {
    let key=values.remove("TRACKER_API_KEY").filter(|s|!s.is_empty());
    let state=values.remove("PLANNER_STATE_PATH").filter(|s|!s.is_empty()).map(PathBuf::from);
    if visible {return Ok((None,None));}
    if key.as_deref().is_some_and(|s|lap_tracker::validate_api_key(s).is_err()) {
        return Err("TRACKER_API_KEY: неверный формат локального ключа.".into());
    }
    if state.as_ref().is_some_and(|p|!p.is_absolute()) {
        return Err("PLANNER_STATE_PATH: требуется абсолютный путь в приватной папке.".into());
    }
    Ok((key,state))
}

pub fn load_settings(opts: Options) -> Result<Settings, String> {
    let mut values = match opts.config { Some(path) => read_file(&path)?, None => BTreeMap::new() };
    for field in FIELDS {
        if opts.planner_only && matches!(field, "EMULATOR_PATH" | "AVD_NAME" | "GRPC_PORT" | "TRACKER_API_KEY") { continue; }
        if opts.visible && matches!(field, "BOT_TOKEN" | "ALLOWED_USER_IDS" | "TRACKER_API_KEY" | "PLANNER_STATE_PATH") { continue; }
        if let Some(value) = std::env::var_os(field) {
            let value = value.into_string().map_err(|_| format!("{field}: неверная кодировка."))?;
            values.insert(field.to_string(), value);
        }
    }
    let (token, allowed_user_ids) = if opts.visible {
        // Never carry Telegram credentials into a manual-login session.
        values.remove("BOT_TOKEN");
        values.remove("ALLOWED_USER_IDS");
        (None, BTreeSet::new())
    } else {
        let token = values.remove("BOT_TOKEN").filter(|s| !s.is_empty());
        if token.as_deref().is_some_and(|s| !validate_token(s)) {
            return Err("BOT_TOKEN: неверный формат токена Telegram-бота.".into());
        }
        let ids = opts.allowed_user_ids.or_else(|| values.remove("ALLOWED_USER_IDS")).unwrap_or_default();
        let allowed_user_ids = parse_ids(&ids)?;
        if !opts.check && allowed_user_ids.is_empty() {
            return Err("Укажите ALLOWED_USER_IDS или --allowed-user-ids перед запуском бота.".into());
        }
        (token, allowed_user_ids)
    };
    // Planner-only never reads inherited SDK selectors or instantiates a
    // network tracker. Existing protected files may be reused: ignore their
    // device/tracker fields, rather than silently switching modes.
    if opts.planner_only { values.remove("TRACKER_API_KEY"); }
    let (tracker_key, planner_state) = optional_extensions(&mut values, opts.visible)?;
    if opts.planner_only {
        return Ok(Settings { token, tracker_key: None, planner_state, allowed_user_ids,
            emulator_path: PathBuf::new(), avd_name: String::new(), grpc_port: 0,
            headless: true, planner_only: true, start: false });
    }
    let emulator_path = opts.emulator_path.or_else(|| values.remove("EMULATOR_PATH"))
        .map(PathBuf::from).unwrap_or_else(|| {
            std::env::var_os("ANDROID_HOME").or_else(|| std::env::var_os("ANDROID_SDK_ROOT"))
                .map(|dir| PathBuf::from(dir).join("emulator").join("emulator"))
                .unwrap_or_else(|| PathBuf::from("emulator"))
        });
    if emulator_path.as_os_str().is_empty() {
        return Err("EMULATOR_PATH: путь не должен быть пустым.".into());
    }
    let avd_name = opts.avd_name.or_else(|| values.remove("AVD_NAME")).unwrap_or_default();
    if (!opts.check || !avd_name.is_empty()) && !safe_avd(&avd_name) {
        return Err("Укажите существующий AVD через AVD_NAME или --avd-name (буквы, цифры, '.', '-', '_').".into());
    }
    let grpc_port = opts.grpc_port.or_else(|| values.remove("GRPC_PORT")).unwrap_or_else(|| "0".into())
        .parse::<u16>().map_err(|_| "GRPC_PORT: ожидается 0–65535 (0 — автообнаружение).".to_string())?;
    Ok(Settings { token, tracker_key, planner_state, allowed_user_ids, emulator_path, avd_name, grpc_port, headless: !opts.visible, planner_only: false, start: opts.start })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_without_reflecting_secret() {
        assert!(validate_token("1234:abcdefghijk_-"));
        assert!(!validate_token("wrong token"));
        assert_eq!(parse_ids("5,7,5").unwrap(), BTreeSet::from([5, 7]));
        assert!(parse_ids("5,-1").is_err());
        assert!(parse_ids("5,").is_err());
        assert!(safe_avd("Pixel_8_API_34"));
        assert!(!safe_avd("-bad"));
        let error = parse_args(["--token=SECRET".to_string()]).err().unwrap();
        assert!(!error.contains("SECRET"));
    }

    #[test]
    fn optional_extensions_validate_without_network_or_secret_echo() {
        let mut bad = BTreeMap::from([("TRACKER_API_KEY".into(),"invalid_secret_example".into())]);
        let result=optional_extensions(&mut bad,false).unwrap_err();
        assert!(!result.contains("invalid_secret_example"));
        let mut relative=BTreeMap::from([("PLANNER_STATE_PATH".into(),"not_absolute.json".into())]);
        assert!(optional_extensions(&mut relative,false).is_err());
        let mut ignored=BTreeMap::from([("TRACKER_API_KEY".into(),"bad_private_value".into()),("PLANNER_STATE_PATH".into(),"bad".into())]);
        assert_eq!(optional_extensions(&mut ignored,true).unwrap(),(None,None));
    }

    #[test]
    fn visible_login_has_no_telegram_settings() {
        let opts = parse_args(["--visible", "--avd-name", "Test_AVD", "--grpc-port", "0", "--emulator-path", "/unused"].map(str::to_string)).unwrap();
        let settings = load_settings(opts).unwrap();
        assert!(!settings.headless);
        assert!(!settings.start);
        assert!(settings.token.is_none());
        assert!(settings.allowed_user_ids.is_empty());
        assert_eq!(settings.avd_name, "Test_AVD");
        assert!(parse_args(["--visible", "--start"].map(str::to_string)).is_err());
        assert!(parse_args(["--visible", "--allowed-user-ids", "5"].map(str::to_string)).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_insecure_file_or_symlink_before_reading_secrets() {
        use std::fs::{self, OpenOptions};
        use std::io::Write;
        use std::os::unix::fs::{symlink, OpenOptionsExt, PermissionsExt};
        use std::time::{SystemTime, UNIX_EPOCH};
        let root = std::env::temp_dir().join(format!("lap-config-unit-{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&root).unwrap();
        let path = root.join("safe.conf");
        let linked = root.join("linked.conf");
        let mut file = OpenOptions::new().create_new(true).write(true).mode(0o600).open(&path).unwrap();
        writeln!(file, "BOT_TOKEN=1234:FAKE-SECRET").unwrap();
        drop(file);
        assert!(read_file(&path).is_ok());
        symlink(&path, &linked).unwrap();
        let linked_result = read_file(&linked);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        let unsafe_result = read_file(&path);
        fs::remove_file(linked).unwrap();
        fs::remove_file(path).unwrap();
        fs::remove_dir(root).unwrap();
        assert!(!linked_result.err().unwrap().contains("FAKE-SECRET"));
        assert!(!unsafe_result.err().unwrap().contains("FAKE-SECRET"));
    }

    #[test]
    fn parses_only_known_config_keys() {
        let values = parse_file("# comment\nBOT_TOKEN='1234:abcdefghijk'\nALLOWED_USER_IDS=1,2\n").unwrap();
        assert_eq!(values.get("ALLOWED_USER_IDS").map(String::as_str), Some("1,2"));
        assert!(parse_file("BOT_TOKEN=first\nBOT_TOKEN=second").is_err());
        assert!(parse_file("OTHER=SECRET").is_err());
        assert!(parse_file("BOT_TOKEN='missing").is_err());
    }
}
