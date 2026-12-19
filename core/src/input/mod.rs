//! Shared keyboard, pointer, and host-cursor wire protocol.
//!
//! Sender-side USB/IP injection lives in [`crate::sender::input`].

use serde::{Deserialize, Serialize};

/// Label of the WebRTC data channel that carries keyboard and pointer input.
pub const INPUT_CHANNEL_LABEL: &str = "input";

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
///
/// ```rust
/// use nictus_core::input::MouseEvent;
///
/// let visible_cursor = MouseEvent::MoveAbsolute {
///     x: 32_767,
///     y: 16_384,
/// };
/// let hidden_cursor = MouseEvent::MoveRelative { dx: 24, dy: -8 };
///
/// assert!(matches!(visible_cursor, MouseEvent::MoveAbsolute { .. }));
/// assert!(matches!(hidden_cursor, MouseEvent::MoveRelative { .. }));
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MouseEvent {
    /// Moves the host pointer to normalized capture coordinates.
    MoveAbsolute {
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
/// let encoded = keyboard.to_msgpack().unwrap();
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
    pub fn from_msgpack(bytes: &[u8]) -> std::result::Result<Self, rmp_serde::decode::Error> {
        rmp_serde::from_slice(bytes)
    }

    /// Encodes this message using the named-field MessagePack representation.
    pub fn to_msgpack(&self) -> std::result::Result<Vec<u8>, rmp_serde::encode::Error> {
        rmp_serde::to_vec_named(self)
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
/// let encoded = message.to_msgpack().unwrap();
///
/// assert_eq!(
///     HostCursorStateMessage::from_msgpack(&encoded).unwrap(),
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

    /// Decodes one named-field MessagePack host-cursor message.
    pub fn from_msgpack(bytes: &[u8]) -> std::result::Result<Self, rmp_serde::decode::Error> {
        rmp_serde::from_slice(bytes)
    }

    /// Encodes this message using the named-field MessagePack representation.
    pub fn to_msgpack(&self) -> std::result::Result<Vec<u8>, rmp_serde::encode::Error> {
        rmp_serde::to_vec_named(self)
    }
}
