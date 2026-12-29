//! Opt-in, owner-scoped local reminder records. No background sender, game
//! actions, credential collection, network calls or persistent storage.
use lap_core::BotExtension;
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_OWNERS: usize = 64;
const MAX_RECORDS: usize = 100;
const MAX_OWNER_ID: i64 = 4_503_599_627_370_495;
const MAX_TIME: i64 = 253_402_300_799;
const MAX_ID: u64 = 1_000_000_000_000;
const MAX_MINUTES: u64 = 43_200;
const MAX_LABEL: usize = 180;
const MAX_SHOWN: usize = 12;
const HELP: &str = "Локальные напоминания (по умолчанию выключены, только в памяти):\n/reminders_on — включить явно\n/reminder_add <категория> <мин> <описание> (или /remind)\n/reminders — состояния и ближайшие сроки\n/reminders_due — наступившие неподтверждённые сроки\n/reminder_ack <id> — подтвердить наступивший срок\n/reminder_cancel <id> — отменить\n/reminder_archive — убрать подтверждённые/отменённые\n/reminders_off — приостановить\nПроверяются только по вашей команде; фоновых сообщений и игровых действий нет. Не вводите секреты в описания.";
const DISABLED: &str = "Локальные напоминания выключены. Включите явно через /reminders_on. Фоновых сообщений и игровых действий нет.";
const CATEGORIES: [&str; 12] = ["construction", "research", "resources", "troops", "heroes", "equipment", "alliance", "events", "caravans", "rewards", "shield", "reports"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Open,
    Acknowledged { at: i64 },
    Cancelled { at: i64 },
}
struct Record {
    id: u64,
    category: &'static str,
    label: String,
    due: i64,
    outcome: Outcome,
}
impl Record {
    fn open(&self) -> bool { self.outcome == Outcome::Open }
    fn due(&self, now: i64) -> bool { self.open() && self.due <= now }
}

#[derive(Default)]
struct Owner {
    enabled: bool,
    next_id: u64,
    records: Vec<Record>,
}

/// Separate in-memory namespace per explicitly authorized owner. Installation
/// does not enable any reminders; each owner opts in through their own command.
#[derive(Default)]
pub struct LocalReminders {
    owners: Mutex<BTreeMap<i64, Owner>>,
}

impl LocalReminders {
    pub fn new() -> Self { Self::default() }

    fn accepts_name(name: &str) -> bool {
        matches!(name, "/reminders_on" | "/reminders_off" | "/reminders" | "/reminders_due" | "/reminder_add" | "/remind" | "/reminder_ack" | "/reminder_cancel" | "/reminder_archive")
    }

    /// Deterministic entry point: use only an owner ID already authenticated by
    /// the private core dispatcher. `now` is UTC Unix seconds. Due is exactly
    /// `now >= deadline`; querying doesn't acknowledge or execute anything.
    pub fn handle_at(&self, owner_id: i64, command: &str, now: i64) -> Option<String> {
        let head = command.split_whitespace().next()?;
        if !Self::accepts_name(head) { return None; }
        if !(1..=MAX_OWNER_ID).contains(&owner_id) || !(0..=MAX_TIME).contains(&now)
            || command.len() > 512 || command.chars().any(|c| c.is_control()) {
            return Some("Некорректная команда напоминаний.".into());
        }
        let args: Vec<_> = command.split_whitespace().collect();
        let mut owners = match self.owners.lock() {
            Ok(value) => value,
            Err(_) => return Some("Локальные напоминания недоступны.".into()),
        };
        if head == "/reminders_on" && args.len() == 1 {
            if !owners.contains_key(&owner_id) && owners.len() >= MAX_OWNERS {
                return Some("Достигнут локальный лимит владельцев напоминаний.".into());
            }
            let owner = owners.entry(owner_id).or_default();
            if owner.enabled { return Some("Локальные напоминания уже включены.".into()); }
            owner.enabled = true;
            return Some("Локальные напоминания включены. Проверяйте сроки через /reminders_due. Фоновых сообщений нет.".into());
        }
        let owner = owners.get_mut(&owner_id);
        if head == "/reminders_off" && args.len() == 1 {
            let Some(owner) = owner else { return Some(DISABLED.into()); };
            owner.enabled = false;
            return Some("Локальные напоминания приостановлены. Записи остались в памяти; возобновление — /reminders_on.".into());
        }
        let Some(owner) = owner else { return Some(DISABLED.into()); };
        // Explicit cancellation/archive is allowed even while paused; an owner
        // must never need to enable monitoring to discard their chosen records.
        if head == "/reminder_cancel" { return Some(cancel(owner, &args, now)); }
        if head == "/reminder_archive" && args.len() == 1 {
            let before = owner.records.len();
            owner.records.retain(Record::open);
            let removed = before - owner.records.len();
            return Some(format!("Убрано подтверждённых/отменённых: {removed}. Открытые сохранены; номера не переиспользуются."));
        }
        if !owner.enabled { return Some(DISABLED.into()); }
        let reply = match head {
            "/reminder_add" | "/remind" => add(owner, &args, now),
            "/reminders" if args.len() == 1 => list(owner, now, false),
            "/reminders_due" if args.len() == 1 => list(owner, now, true),
            "/reminder_ack" => acknowledge(owner, &args, now),
            _ => HELP.into(),
        };
        Some(reply)
    }
}

impl BotExtension for LocalReminders {
    fn accepts(&self, command_name: &str) -> bool { Self::accepts_name(command_name) }
    fn help(&self) -> Option<&str> { Some(HELP) }
    fn handle(&self, owner_id: i64, command: &str) -> Option<String> {
        if !Self::accepts_name(command.split_whitespace().next()?) { return None; }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()
            .and_then(|d| i64::try_from(d.as_secs()).ok());
        match now {
            Some(now) => self.handle_at(owner_id, command, now),
            None => Some("Системное время недоступно; напоминания не изменены.".into()),
        }
    }
}

fn positive(text: &str, max: u64) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) { return None; }
    let value = text.parse::<u64>().ok()?;
    (value > 0 && value <= max).then_some(value)
}

fn add(owner: &mut Owner, args: &[&str], now: i64) -> String {
    if args.len() < 4 { return "Формат: /reminder_add <категория> <мин 1–43200> <описание>.".into(); }
    let Some(category) = CATEGORIES.iter().copied().find(|value| *value == args[1]) else {
        return format!("Неизвестная категория. Допустимо: {}.", CATEGORIES.join(", "));
    };
    let Some(minutes) = positive(args[2], MAX_MINUTES) else { return "Минуты: целое число от 1 до 43200.".into(); };
    let label = args[3..].join(" ");
    if label.is_empty() || label.len() > MAX_LABEL || label.chars().any(|ch| ch.is_control()) {
        return "Описание должно содержать 1–180 байт без управляющих символов.".into();
    }
    if owner.records.len() >= MAX_RECORDS { return "Лимит 100 записей. Уберите завершённые через /reminder_archive.".into(); }
    let Some(due) = now.checked_add((minutes * 60) as i64).filter(|time| *time <= MAX_TIME) else {
        return "Срок выходит за допустимые пределы.".into();
    };
    let Some(id) = owner.next_id.checked_add(1).filter(|id| *id <= MAX_ID) else { return "Лимит номеров исчерпан.".into(); };
    owner.next_id = id;
    owner.records.push(Record { id, category, label, due, outcome: Outcome::Open });
    format!("Напоминание #{id} ({category}) сохранено в памяти, срок через {minutes} мин (UTC Unix {due}). Проверьте /reminders_due; автоматической отправки нет.")
}

fn list(owner: &Owner, now: i64, only_due: bool) -> String {
    let mut records: Vec<_> = owner.records.iter().filter(|record| record.open() && (!only_due || record.due(now))).collect();
    records.sort_by_key(|r| (r.due, r.id));
    let total = records.len();
    let due_count = owner.records.iter().filter(|r| r.due(now)).count();
    let open = owner.records.iter().filter(|r| r.open()).count();
    let acknowledged = owner.records.iter().filter(|r| matches!(r.outcome, Outcome::Acknowledged { .. })).count();
    let cancelled = owner.records.iter().filter(|r| matches!(r.outcome, Outcome::Cancelled { .. })).count();
    let mut text = format!("Локальные напоминания: открыто {open}, срок наступил {due_count}, подтверждено {acknowledged}, отменено {cancelled}.\n");
    if records.is_empty() {
        text.push_str(if only_due { "Наступивших неподтверждённых сроков нет." } else { "Открытых записей нет." });
        return text;
    }
    text.push_str(&format!("Показано {} из {total}:\n", total.min(MAX_SHOWN)));
    for (index, record) in records.into_iter().take(MAX_SHOWN).enumerate() {
        if index != 0 { text.push('\n'); }
        let timing = if record.due(now) { "срок наступил".into() } else {
            let remaining = (record.due - now) as u64;
            format!("через {} мин", remaining.div_ceil(60))
        };
        text.push_str(&format!("#{} [{}] {} — {timing}", record.id, record.category, record.label));
    }
    text
}

fn parsed_id(args: &[&str]) -> Option<u64> {
    if args.len() != 2 { return None; }
    positive(args[1], MAX_ID)
}
fn acknowledge(owner: &mut Owner, args: &[&str], now: i64) -> String {
    let Some(id) = parsed_id(args) else { return "Формат: /reminder_ack <id>.".into(); };
    let Some(record) = owner.records.iter_mut().find(|r| r.id == id) else { return "Напоминание не найдено у этого владельца.".into(); };
    match record.outcome {
        Outcome::Acknowledged { at } => format!("Напоминание #{id} уже подтверждено (UTC Unix {at})."),
        Outcome::Cancelled { .. } => format!("Напоминание #{id} отменено; подтверждение не применено."),
        Outcome::Open if now < record.due => format!("Срок #{id} ещё не наступил. Подтверждение не применено."),
        Outcome::Open => {
            record.outcome = Outcome::Acknowledged { at: now };
            format!("Срок #{id} подтверждён вручную. Действия в игре не выполняются.")
        }
    }
}
fn cancel(owner: &mut Owner, args: &[&str], now: i64) -> String {
    let Some(id) = parsed_id(args) else { return "Формат: /reminder_cancel <id>.".into(); };
    let Some(record) = owner.records.iter_mut().find(|r| r.id == id) else { return "Напоминание не найдено у этого владельца.".into(); };
    match record.outcome {
        Outcome::Acknowledged { .. } => format!("Напоминание #{id} уже подтверждено; отмена не применена."),
        Outcome::Cancelled { at } => format!("Напоминание #{id} уже отменено (UTC Unix {at})."),
        Outcome::Open => {
            record.outcome = Outcome::Cancelled { at: now };
            format!("Напоминание #{id} отменено.")
        }
    }
}

#[cfg(test)]
mod tests;
