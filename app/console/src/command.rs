use winit::event::{DeviceEvent, WindowEvent};

use nictus_core::receiver::VideoEnhancementConfig;

/// Commands sent from the controller or window event loop to one session
/// worker.
#[derive(Debug)]
pub enum SessionCommand {
    /// One native window event forwarded from the UI thread.
    WindowEvent(WindowEvent),
    /// One native device event forwarded from the UI thread.
    DeviceEvent(DeviceEvent),
    /// Enables or disables decoded audio playback.
    SetAudioEnabled(bool),
    /// Enables or disables remote keyboard and mouse input.
    SetControlEnabled(bool),
    /// Enables, disables, or changes RTX Video enhancement.
    SetEnhancement(VideoEnhancementConfig),
    /// Closes the session and its window.
    Close,
}
