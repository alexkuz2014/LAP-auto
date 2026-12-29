//! Shared manual device control and private Telegram transport.
mod telegram;
mod extensions;
pub use extensions::ExtensionHub;

pub use telegram::{discover_user_id, parse_allowlist, run_bot, run_bot_with_extension, run_scoped_bot, DeviceAction, DeviceResponse, ScopedDeviceControl, validate_token, BotConfig, BotExtension};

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlError {
    message: String,
}

impl ControlError {
    pub fn new(message: impl Into<String>) -> Self {
        Self { message: message.into() }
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
