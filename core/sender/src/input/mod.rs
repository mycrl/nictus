//! Low-latency Windows keyboard and mouse injection.
//!
//! Input is exported as a USB/IP HID device and attached through usbip-win2, so
//! Raw Input applications see a real USB keyboard and mouse.
//!
//! Gamepad injection is intentionally not part of this crate. The exported USB
//! HID device currently contains keyboard and relative mouse collections only.
//!
//! Deserialize the browser MessagePack with serde into [`InputMessage`], then
//! pass it to the single [`Input::send`] method.
//!
//! ```no_run
//! use nictus_core::input::{Input, InputBounds, InputMessage, Key, KeyState, VirtualKey};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let mut input = Input::new(InputBounds::new(0, 0, 1920, 1080))?;
//! input.send(&InputMessage::Keyboard(
//!     Key::Virtual(VirtualKey::new(0x57)).event(KeyState::Down),
//! ), true, true)?;
//! input.send(&InputMessage::Keyboard(
//!     Key::Virtual(VirtualKey::new(0x57)).event(KeyState::Up),
//! ), true, true)?;
//! # Ok(())
//! # }
//! ```

mod cursor;
mod service;

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{RecvTimeoutError, SyncSender, TrySendError, sync_channel},
    },
    thread::Builder,
    time::Duration,
};

use serde::{Deserialize, Serialize};

pub(crate) use cursor::CursorStateMonitor;

const INPUT_QUEUE: usize = 256;
const INPUT_WORKER_STOP_INTERVAL: Duration = Duration::from_millis(100);

/// A Windows virtual-key code.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct VirtualKey(u16);

impl VirtualKey {
    /// Creates a virtual-key code from its numeric value.
    pub const fn new(value: u16) -> Self {
        Self(value)
    }

    /// Returns the numeric virtual-key code.
    pub const fn get(self) -> u16 {
        self.0
    }
}

/// A physical keyboard scan code.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanCode {
    code: u16,
    extended: bool,
}

impl ScanCode {
    /// Creates a scan-code event.
    pub const fn new(code: u16, extended: bool) -> Self {
        Self { code, extended }
    }

    /// Returns the hardware scan code.
    pub const fn code(self) -> u16 {
        self.code
    }

    /// Returns whether this is an extended scan code.
    pub const fn is_extended(self) -> bool {
        self.extended
    }
}

/// A physical key addressed by either virtual key or scan code.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Key {
    /// Use a Windows virtual-key code.
    Virtual(VirtualKey),
    /// Use a hardware scan code.
    Scan(ScanCode),
}

impl Key {
    /// Combines this key with a down or up state.
    pub const fn event(self, state: KeyState) -> KeyboardEvent {
        KeyboardEvent::new(self, state)
    }
}

/// Whether a keyboard key is pressed or released.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KeyState {
    /// Press the key.
    Down,
    /// Release the key.
    Up,
}

/// One keyboard transition sent from the renderer.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyboardEvent {
    key: Key,
    state: KeyState,
}

impl KeyboardEvent {
    /// Creates one keyboard event.
    pub const fn new(key: Key, state: KeyState) -> Self {
        Self { key, state }
    }

    /// Returns the addressed key.
    pub const fn key(self) -> Key {
        self.key
    }

    /// Returns the key state.
    pub const fn state(self) -> KeyState {
        self.state
    }
}

/// A mouse button.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MouseButton {
    /// Primary button.
    Left,
    /// Secondary button.
    Right,
    /// Wheel button.
    Middle,
    /// First extended button.
    X1,
    /// Second extended button.
    X2,
}

/// Whether a mouse button is pressed or released.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ButtonState {
    /// Press the button.
    Down,
    /// Release the button.
    Up,
}

/// One mouse event sent from the renderer.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MouseEvent {
    /// Repositions the host pointer to normalized capture coordinates.
    SyncPosition {
        /// Normalized horizontal coordinate.
        x: u16,
        /// Normalized vertical coordinate.
        y: u16,
    },
    /// Moves relative to the current pointer position.
    MoveRelative {
        /// Horizontal movement in mouse units.
        dx: i32,
        /// Vertical movement in mouse units.
        dy: i32,
    },
    /// Presses or releases a button.
    Button {
        /// Button to update.
        button: MouseButton,
        /// New button state.
        state: ButtonState,
    },
    /// Rotates the vertical wheel.
    Wheel {
        /// Browser-style signed wheel delta; positive values scroll down and
        /// one notch is normally `120`.
        delta: i32,
    },
    /// Rotates the horizontal wheel.
    HorizontalWheel {
        /// Signed wheel delta; one notch is normally `120`.
        delta: i32,
    },
}

/// One input signal received from the renderer.
///
/// The wire format is named-field MessagePack and contains exactly one signal.
///
/// ```
/// use nictus_core::input::{InputMessage, Key, KeyState, MouseEvent, ScanCode};
///
/// let keyboard =
///     InputMessage::Keyboard(Key::Scan(ScanCode::new(0x11, false)).event(KeyState::Down));
/// let encoded = rmp_serde::to_vec_named(&keyboard).unwrap();
/// assert_eq!(InputMessage::from_msgpack(&encoded).unwrap(), keyboard);
///
/// // Bytes emitted by @msgpack/msgpack for the same value.
/// let from_renderer = [
///     0x81, 0xa8, b'k', b'e', b'y', b'b', b'o', b'a', b'r', b'd', 0x82, 0xa3, b'k', b'e', b'y',
///     0x81, 0xa4, b's', b'c', b'a', b'n', 0x82, 0xa4, b'c', b'o', b'd', b'e', 0x11, 0xa8, b'e',
///     b'x', b't', b'e', b'n', b'd', b'e', b'd', 0xc2, 0xa5, b's', b't', b'a', b't', b'e', 0xa4,
///     b'd', b'o', b'w', b'n',
/// ];
/// assert_eq!(
///     InputMessage::from_msgpack(&from_renderer).unwrap(),
///     keyboard
/// );
///
/// let mouse = InputMessage::Mouse(MouseEvent::MoveRelative { dx: 12, dy: -3 });
/// let from_renderer = [
///     0x81, 0xa5, b'm', b'o', b'u', b's', b'e', 0x81, 0xac, b'm', b'o', b'v', b'e', b'R', b'e',
///     b'l', b'a', b't', b'i', b'v', b'e', 0x82, 0xa2, b'd', b'x', 0x0c, 0xa2, b'd', b'y', 0xfd,
/// ];
/// assert_eq!(InputMessage::from_msgpack(&from_renderer).unwrap(), mouse);
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InputMessage {
    /// One keyboard transition.
    Keyboard(KeyboardEvent),
    /// One mouse event.
    Mouse(MouseEvent),
}

impl InputMessage {
    /// Decodes one named-field MessagePack message.
    pub fn from_msgpack(bytes: &[u8]) -> Result<Self> {
        Ok(rmp_serde::from_slice(bytes)?)
    }
}

/// Host-side pointer visibility reported to the browser.
///
/// The browser displays its native cursor when the host pointer is visible and
/// requests Pointer Lock when the host application hides it.
///
/// ```
/// use nictus_core::input::{HostCursorState, HostCursorStateMessage};
///
/// let message = HostCursorStateMessage::new(HostCursorState::new(false));
/// let encoded = rmp_serde::to_vec_named(&message).unwrap();
///
/// assert_eq!(
///     rmp_serde::from_slice::<HostCursorStateMessage>(&encoded).unwrap(),
///     message,
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostCursorState {
    visible: bool,
}

impl HostCursorState {
    /// Creates a host cursor state from its visibility flag.
    pub const fn new(visible: bool) -> Self {
        Self { visible }
    }

    /// Returns whether Windows currently reports the pointer as visible.
    pub const fn is_visible(self) -> bool {
        self.visible
    }
}

/// One host-state message sent from the native side over the input channel.
///
/// The named MessagePack representation is `{"cursor":{"visible":true}}`,
/// matching the browser SDK protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostCursorStateMessage {
    cursor: HostCursorState,
}

impl HostCursorStateMessage {
    /// Creates one host cursor state message.
    pub const fn new(cursor: HostCursorState) -> Self {
        Self { cursor }
    }

    /// Returns the contained cursor state.
    pub const fn cursor(self) -> HostCursorState {
        self.cursor
    }
}

/// Desktop rectangle used to constrain visible relative pointer movement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputBounds {
    /// Left edge in Windows virtual-desktop coordinates.
    pub left: i32,
    /// Top edge in Windows virtual-desktop coordinates.
    pub top: i32,
    /// Width in desktop pixels.
    pub width: u32,
    /// Height in desktop pixels.
    pub height: u32,
}

impl InputBounds {
    /// Creates relative movement bounds for one monitor or window region.
    pub const fn new(left: i32, top: i32, width: u32, height: u32) -> Self {
        Self {
            left,
            top,
            width,
            height,
        }
    }

    /// Clips a relative pointer delta against this desktop rectangle.
    ///
    /// A pointer inside the rectangle cannot cross an edge. When the pointer is
    /// already outside, only deltas directed back toward the rectangle are
    /// retained.
    ///
    /// ```
    /// use nictus_core::input::InputBounds;
    ///
    /// let bounds = InputBounds::new(0, 0, 1920, 1080);
    ///
    /// assert_eq!(bounds.constrain_delta(1900, 500, 100, 0), (19, 0));
    /// assert_eq!(bounds.constrain_delta(1919, 500, 100, 0), (0, 0));
    /// assert_eq!(bounds.constrain_delta(-20, 500, 10, 0), (10, 0));
    /// assert_eq!(bounds.constrain_delta(-20, 500, -10, 0), (0, 0));
    /// ```
    pub fn constrain_delta(self, current_x: i32, current_y: i32, dx: i32, dy: i32) -> (i32, i32) {
        if self.width == 0 || self.height == 0 {
            return (0, 0);
        }

        let right = self.left.saturating_add_unsigned(self.width - 1);
        let bottom = self.top.saturating_add_unsigned(self.height - 1);

        (
            constrain_axis(current_x, dx, self.left, right),
            constrain_axis(current_y, dy, self.top, bottom),
        )
    }
}

fn constrain_axis(current: i32, delta: i32, minimum: i32, maximum: i32) -> i32 {
    if current < minimum {
        return delta.max(0);
    }
    if current > maximum {
        return delta.min(0);
    }

    delta.clamp(
        minimum.saturating_sub(current),
        maximum.saturating_sub(current),
    )
}

/// Cloneable dispatcher for one bounded input worker queue.
#[derive(Clone)]
pub(crate) struct InputDispatcher {
    sender: SyncSender<InputMessage>,
    stopped: Arc<AtomicBool>,
}

impl InputDispatcher {
    /// Queues one input event without blocking the WebRTC callback.
    pub(crate) fn send(&self, message: InputMessage) {
        match self.sender.try_send(message) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                tracing::warn!(target: "input", "dropping remote input because the queue is full");
            }
            Err(TrySendError::Disconnected(_)) => {
                self.stopped.store(true, Ordering::Release);
            }
        }
    }
}

/// Owns keyboard/mouse injection and host cursor visibility monitoring.
pub(crate) struct InputWorker {
    dispatcher: InputDispatcher,
    _cursor: CursorStateMonitor,
}

impl InputWorker {
    /// Starts injection and cursor monitoring for one desktop rectangle.
    pub(crate) fn start<F>(
        bounds: InputBounds,
        confine_cursor: bool,
        sync_cursor_position: bool,
        publish_cursor: F,
    ) -> Result<Self>
    where
        F: Fn(HostCursorState) -> bool + Send + Sync + 'static,
    {
        let cursor = CursorStateMonitor::start(publish_cursor)?;
        let cursor_visible = cursor.shared_visibility();
        let stopped = Arc::new(AtomicBool::new(false));
        let worker_stopped = stopped.clone();
        let (sender, receiver) = sync_channel::<InputMessage>(INPUT_QUEUE);
        let mut input = Input::new(bounds)?;

        Builder::new()
            .name("nictus-input".to_owned())
            .spawn(move || {
                while !worker_stopped.load(Ordering::Acquire) {
                    let message = match receiver.recv_timeout(INPUT_WORKER_STOP_INTERVAL) {
                        Ok(message) => message,
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => break,
                    };

                    if let Err(error) = input.send(
                        &message,
                        confine_cursor && cursor_visible.load(Ordering::Acquire),
                        sync_cursor_position && cursor_visible.load(Ordering::Acquire),
                    ) {
                        tracing::warn!(%error, "failed to inject browser input");
                    }
                }
            })
            .map_err(InputError::Io)?;

        Ok(Self {
            dispatcher: InputDispatcher { sender, stopped },
            _cursor: cursor,
        })
    }

    /// Returns a cloneable handle for queuing browser input.
    pub(crate) fn dispatcher(&self) -> InputDispatcher {
        self.dispatcher.clone()
    }

    /// Stops accepting and injecting browser input.
    pub(crate) fn stop(&mut self) {
        self.dispatcher.stopped.store(true, Ordering::Release);
    }
}

/// The USB/IP-backed input injector.
#[derive(Debug)]
pub struct Input {
    bounds: InputBounds,
    usbip: service::UsbIp,
}

impl Input {
    /// Starts the loopback USB/IP server and attaches its HID device.
    pub fn new(bounds: InputBounds) -> Result<Self> {
        Ok(Self {
            bounds,
            usbip: service::UsbIp::start()?,
        })
    }

    /// Injects one message already deserialized by serde at the RTC boundary.
    ///
    /// When `confine_to_bounds` is true, relative movement is clipped so a
    /// visible pointer cannot leave the configured desktop rectangle.
    /// `allow_position_sync` controls whether explicit position sync events may
    /// call `SetCursorPos`.
    pub fn send(
        &mut self,
        message: &InputMessage,
        confine_to_bounds: bool,
        allow_position_sync: bool,
    ) -> Result<()> {
        self.usbip.send(
            message,
            confine_to_bounds.then_some(self.bounds),
            allow_position_sync,
        )
    }
}

/// Result type used by this crate.
pub type Result<T> = std::result::Result<T, InputError>;

/// An input event could not be inserted into the Windows input stream.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum InputError {
    /// The renderer sent malformed or incompatible MessagePack.
    #[error("invalid input message: {0}")]
    InvalidMessage(#[from] rmp_serde::decode::Error),

    /// A Windows cursor API failed while reading pointer state.
    #[error("Windows cursor operation failed: {0}")]
    Windows(#[from] windows::core::Error),

    /// A USB/IP operation failed.
    #[error("USB/IP input failed: {0}")]
    UsbIp(String),

    /// usbip-win2 or its command-line client could not be found.
    #[error("usbip-win2 is unavailable; install it or set USBIP_EXE")]
    UsbIpUnavailable,

    /// A USB/IP backend I/O operation failed.
    #[error("USB/IP input I/O failed: {0}")]
    Io(#[from] std::io::Error),

    /// The input event cannot be represented by the HID device.
    #[error("the USB HID input device does not support this event")]
    UnsupportedEvent,
}
