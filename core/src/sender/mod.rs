//! WebRTC sender sessions, desktop capture, and encoder integration.

pub mod capture;
pub mod desktop;
mod encoder_adapter;
pub mod input;
pub mod session;
pub mod texture_slots;

pub use desktop::{DesktopSender, DesktopSenderConfig, DesktopSenderError, DesktopSenderResult};
pub use session::{
    SenderInputHandle, SenderMediaHandle, SenderSession, SenderSessionConfig, SenderSessionError,
    SenderSessionResult,
};
