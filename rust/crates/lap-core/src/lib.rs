//! Shared manual device control and private Telegram transport.
mod telegram;
mod extensions;
pub use extensions::ExtensionHub;

pub use telegram::{discover_user_id, parse_allowlist, run_bot, run_bot_with_extension, run_planner_bot, run_scoped_bot, DeviceAction, DeviceResponse, ScopedDeviceControl, validate_token, BotConfig, BotExtension};

#[cfg(feature="scoped-fixture")]
pub use telegram::run_scoped_fixture;

use std::fmt;

/// A read-only screenshot from the device, with its current dimensions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Only navigation keys are exposed: no arbitrary key injection or credential entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlKey {
    Back,
    Home,
}

/// Bounded local diagnostic for Telegram's update receiver. It never contains
/// remote descriptions, request URLs, tokens, challenge contents, or chat IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TelegramReceiverIssue { Conflict, Unauthorized, Transport, RateLimited, Other }

impl TelegramReceiverIssue {
    pub fn hint_ru(self) -> &'static str {
        match self {
            Self::Conflict => "Telegram 409: другой экземпляр бота получает обновления или настроен webhook. Для этого бота оставьте один получатель. Для параллельного теста используйте отдельного бота. Менять токен не требуется.",
            Self::Unauthorized => "Telegram отклонил токен (401). Проверьте токен выбранного бота в локальных настройках; не отправляйте его в чат.",
            Self::Transport => "Не удалось связаться с Telegram или прочитать ответ сервиса. Проверьте соединение и повторите позже.",
            Self::RateLimited => "Telegram временно ограничил запросы. Подождите и повторите позже.",
            Self::Other => "Не удалось завершить запрос к Telegram. Проверьте локальные настройки и повторите позже.",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlError {
    message: String,
    // None for device errors and local validation; never infer type from text.
    receiver_issue: Option<TelegramReceiverIssue>,
}

impl ControlError {
    pub fn new(message: impl Into<String>) -> Self {
        Self { message: message.into(), receiver_issue: None }
    }

    pub(crate) fn receiver(message: String, issue: TelegramReceiverIssue) -> Self {
        Self { message, receiver_issue: Some(issue) }
    }

    pub fn telegram_receiver_issue(&self) -> Option<TelegramReceiverIssue> {
        self.receiver_issue
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for ControlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ControlError {}

/// Synchronous device adapter. Implementations must serialize device operations
/// with their own callers and reject out-of-frame coordinates.
pub trait Control: Send + Sync {
    fn status(&self) -> Result<String, ControlError>;
    fn screenshot(&self) -> Result<Frame, ControlError>;
    fn tap(&self, x: u32, y: u32) -> Result<(), ControlError>;
    fn swipe(&self, x1: u32, y1: u32, x2: u32, y2: u32, duration_ms: u32) -> Result<(), ControlError>;
    fn key(&self, key: ControlKey) -> Result<(), ControlError>;
    fn start(&self) -> Result<(), ControlError>;
    fn stop(&self) -> Result<(), ControlError>;
}
