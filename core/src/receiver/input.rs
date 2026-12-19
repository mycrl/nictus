use std::{collections::HashSet, sync::Arc};

use parking_lot::Mutex;
use winit::{
    dpi::PhysicalSize,
    event::{ElementState, MouseButton, MouseScrollDelta},
    keyboard::KeyCode,
    window::{CursorGrabMode, Window},
};

use crate::{
    cxx::streamer::DataState,
    input::{
        ButtonState as RemoteButtonState, InputMessage, Key, KeyState as RemoteKeyState,
        MouseButton as RemoteMouseButton, MouseEvent, VirtualKey,
    },
    rtc::channel::RTCDataChannel,
};

/// Cloneable input-channel sender used by the receiver input controller.
#[derive(Clone)]
pub struct ReceiverInputSender {
    channel: Arc<RTCDataChannel>,
}

impl ReceiverInputSender {
    pub fn new(channel: Arc<RTCDataChannel>) -> Self {
        Self { channel }
    }

    pub fn send(&self, message: &InputMessage) -> bool {
        if self.channel.get_state() != DataState::DataStateOpen {
            return false;
        }

        let Ok(payload) = message.to_msgpack() else {
            return false;
        };
        self.channel.send(&payload);
        true
    }
}

#[derive(Clone, Copy)]
struct InputState {
    control_enabled: bool,
    focused: bool,
    host_cursor_visible: bool,
    size: PhysicalSize<u32>,
    locked: bool,
    last_absolute: Option<(u16, u16)>,
}

struct HeldInput {
    keys: HashSet<u16>,
    buttons: HashSet<RemoteMouseButton>,
}

/// Core-owned receiver keyboard, mouse, and host-cursor controller.
pub struct ReceiverInput {
    window: Arc<Window>,
    sender: ReceiverInputSender,
    state: Mutex<InputState>,
    held: Mutex<HeldInput>,
}

impl ReceiverInput {
    pub fn new(window: Arc<Window>, sender: ReceiverInputSender) -> Self {
        let size = window.inner_size();

        Self {
            window,
            sender,
            state: Mutex::new(InputState {
                control_enabled: false,
                focused: false,
                host_cursor_visible: true,
                size,
                locked: false,
                last_absolute: None,
            }),
            held: Mutex::new(HeldInput {
                keys: HashSet::new(),
                buttons: HashSet::new(),
            }),
        }
    }

    pub fn set_window_size(&self, size: PhysicalSize<u32>) {
        let mut state = self.state.lock();
        state.size = size;
        state.last_absolute = None;
    }

    pub fn set_host_cursor_visible(&self, visible: bool) {
        let capture = {
            let mut state = self.state.lock();
            if state.host_cursor_visible == visible {
                return;
            }

            self.release_all();
            state.host_cursor_visible = visible;
            state.last_absolute = None;
            update_pointer_state(&mut state)
        };

        if let Some(locked) = capture {
            self.apply_pointer_capture(locked);
        }
    }

    pub fn set_control_enabled(&self, enabled: bool) {
        let capture = {
            let mut state = self.state.lock();
            if state.control_enabled == enabled {
                return;
            }

            if !enabled {
                self.release_all();
            }

            state.control_enabled = enabled;
            update_pointer_state(&mut state)
        };

        if let Some(locked) = capture {
            self.apply_pointer_capture(locked);
        }
    }

    pub fn set_focused(&self, focused: bool) {
        let capture = {
            let mut state = self.state.lock();
            if state.focused == focused {
                return;
            }

            if !focused {
                self.release_all();
            }

            state.focused = focused;
            update_pointer_state(&mut state)
        };

        if let Some(locked) = capture {
            self.apply_pointer_capture(locked);
        }
    }

    pub fn handle_key(&self, code: KeyCode, element_state: ElementState, repeat: bool) {
        if repeat {
            return;
        }

        let state = self.state.lock();
        if !state.control_enabled || !state.focused {
            return;
        }

        let Some(virtual_key) = virtual_key(code) else {
            return;
        };
        let remote_state = match element_state {
            ElementState::Pressed => {
                if !self.held.lock().keys.insert(virtual_key) {
                    return;
                }

                RemoteKeyState::Down
            }
            ElementState::Released => {
                self.held.lock().keys.remove(&virtual_key);
                RemoteKeyState::Up
            }
        };
        let message =
            InputMessage::Keyboard(Key::Virtual(VirtualKey::new(virtual_key)).event(remote_state));
        let _ = self.sender.send(&message);
    }

    pub fn handle_cursor_moved(&self, x: f64, y: f64, frame_size: Option<(u32, u32)>) {
        let mut state = self.state.lock();
        if !state.control_enabled || !state.focused || !state.host_cursor_visible {
            return;
        }

        let window_width = f64::from(state.size.width.max(1));
        let window_height = f64::from(state.size.height.max(1));
        let (left, top, width, height) = match frame_size {
            Some((frame_width, frame_height)) if frame_width > 0 && frame_height > 0 => {
                let scale = (window_width / f64::from(frame_width))
                    .min(window_height / f64::from(frame_height));
                let width = f64::from(frame_width) * scale;
                let height = f64::from(frame_height) * scale;
                (
                    (window_width - width) / 2.0,
                    (window_height - height) / 2.0,
                    width,
                    height,
                )
            }
            _ => (0.0, 0.0, window_width, window_height),
        };
        let normalized_x = ((x - left) / width).clamp(0.0, 1.0);
        let normalized_y = ((y - top) / height).clamp(0.0, 1.0);
        let position = (
            (normalized_x * f64::from(u16::MAX)).round() as u16,
            (normalized_y * f64::from(u16::MAX)).round() as u16,
        );

        if state.last_absolute == Some(position) {
            return;
        }

        state.last_absolute = Some(position);
        let message = InputMessage::Mouse(MouseEvent::MoveAbsolute {
            x: position.0,
            y: position.1,
        });
        let _ = self.sender.send(&message);
    }

    pub fn handle_mouse_motion(&self, dx: f64, dy: f64) {
        let state = self.state.lock();
        if !state.control_enabled || !state.focused || state.host_cursor_visible {
            return;
        }

        let dx = dx.round() as i32;
        let dy = dy.round() as i32;
        if dx == 0 && dy == 0 {
            return;
        }

        let message = InputMessage::Mouse(MouseEvent::MoveRelative { dx, dy });
        let _ = self.sender.send(&message);
    }

    pub fn handle_mouse_input(&self, element_state: ElementState, button: MouseButton) {
        let state = self.state.lock();
        if !state.control_enabled || !state.focused {
            return;
        }

        let Some(button) = remote_button(button) else {
            return;
        };
        let state = match element_state {
            ElementState::Pressed => {
                self.held.lock().buttons.insert(button);
                RemoteButtonState::Down
            }
            ElementState::Released => {
                self.held.lock().buttons.remove(&button);
                RemoteButtonState::Up
            }
        };
        let message = InputMessage::Mouse(MouseEvent::Button { button, state });
        let _ = self.sender.send(&message);
    }

    pub fn handle_mouse_wheel(&self, delta: MouseScrollDelta) {
        let state = self.state.lock();
        if !state.control_enabled || !state.focused {
            return;
        }

        let (horizontal, vertical) = match delta {
            MouseScrollDelta::LineDelta(x, y) => {
                ((x * 120.0).round() as i32, (-y * 120.0).round() as i32)
            }
            MouseScrollDelta::PixelDelta(position) => {
                (position.x.round() as i32, position.y.round() as i32)
            }
        };

        if vertical != 0 {
            let _ = self
                .sender
                .send(&InputMessage::Mouse(MouseEvent::Wheel { delta: vertical }));
        }

        if horizontal != 0 {
            let _ = self
                .sender
                .send(&InputMessage::Mouse(MouseEvent::HorizontalWheel {
                    delta: horizontal,
                }));
        }
    }

    pub fn control_enabled(&self) -> bool {
        self.state.lock().control_enabled
    }

    pub fn host_cursor_visible(&self) -> bool {
        self.state.lock().host_cursor_visible
    }

    pub fn shutdown(&self) {
        {
            let mut state = self.state.lock();
            self.release_all();
            state.locked = false;
        }

        let _ = self.window.set_cursor_grab(CursorGrabMode::None);
        self.window.set_cursor_visible(true);
    }

    fn release_all(&self) {
        let (keys, buttons) = {
            let mut held = self.held.lock();
            (
                held.keys.drain().collect::<Vec<_>>(),
                held.buttons.drain().collect::<Vec<_>>(),
            )
        };

        for key in keys {
            let message = InputMessage::Keyboard(
                Key::Virtual(VirtualKey::new(key)).event(RemoteKeyState::Up),
            );
            let _ = self.sender.send(&message);
        }

        for button in buttons {
            let message = InputMessage::Mouse(MouseEvent::Button {
                button,
                state: RemoteButtonState::Up,
            });
            let _ = self.sender.send(&message);
        }
    }

    fn apply_pointer_capture(&self, locked: bool) {
        if locked {
            let _ = self.window.set_cursor_grab(CursorGrabMode::Locked);
            self.window.set_cursor_visible(false);
        } else {
            let _ = self.window.set_cursor_grab(CursorGrabMode::None);
            self.window.set_cursor_visible(true);
        }
    }
}

impl Drop for ReceiverInput {
    fn drop(&mut self) {
        self.release_all();
    }
}

fn remote_button(button: MouseButton) -> Option<RemoteMouseButton> {
    Some(match button {
        MouseButton::Left => RemoteMouseButton::Left,
        MouseButton::Right => RemoteMouseButton::Right,
        MouseButton::Middle => RemoteMouseButton::Middle,
        MouseButton::Back => RemoteMouseButton::X1,
        MouseButton::Forward => RemoteMouseButton::X2,
        MouseButton::Other(_) => return None,
    })
}

fn update_pointer_state(state: &mut InputState) -> Option<bool> {
    let locked = state.control_enabled && state.focused && !state.host_cursor_visible;
    if locked == state.locked {
        return None;
    }

    state.locked = locked;
    if locked {
        state.last_absolute = None;
    }

    Some(locked)
}

fn virtual_key(code: KeyCode) -> Option<u16> {
    Some(match code {
        KeyCode::KeyA => 0x41,
        KeyCode::KeyB => 0x42,
        KeyCode::KeyC => 0x43,
        KeyCode::KeyD => 0x44,
        KeyCode::KeyE => 0x45,
        KeyCode::KeyF => 0x46,
        KeyCode::KeyG => 0x47,
        KeyCode::KeyH => 0x48,
        KeyCode::KeyI => 0x49,
        KeyCode::KeyJ => 0x4A,
        KeyCode::KeyK => 0x4B,
        KeyCode::KeyL => 0x4C,
        KeyCode::KeyM => 0x4D,
        KeyCode::KeyN => 0x4E,
        KeyCode::KeyO => 0x4F,
        KeyCode::KeyP => 0x50,
        KeyCode::KeyQ => 0x51,
        KeyCode::KeyR => 0x52,
        KeyCode::KeyS => 0x53,
        KeyCode::KeyT => 0x54,
        KeyCode::KeyU => 0x55,
        KeyCode::KeyV => 0x56,
        KeyCode::KeyW => 0x57,
        KeyCode::KeyX => 0x58,
        KeyCode::KeyY => 0x59,
        KeyCode::KeyZ => 0x5A,
        KeyCode::Digit0 => 0x30,
        KeyCode::Digit1 => 0x31,
        KeyCode::Digit2 => 0x32,
        KeyCode::Digit3 => 0x33,
        KeyCode::Digit4 => 0x34,
        KeyCode::Digit5 => 0x35,
        KeyCode::Digit6 => 0x36,
        KeyCode::Digit7 => 0x37,
        KeyCode::Digit8 => 0x38,
        KeyCode::Digit9 => 0x39,
        KeyCode::F1 => 0x70,
        KeyCode::F2 => 0x71,
        KeyCode::F3 => 0x72,
        KeyCode::F4 => 0x73,
        KeyCode::F5 => 0x74,
        KeyCode::F6 => 0x75,
        KeyCode::F7 => 0x76,
        KeyCode::F8 => 0x77,
        KeyCode::F9 => 0x78,
        KeyCode::F10 => 0x79,
        KeyCode::F11 => 0x7A,
        KeyCode::F12 => 0x7B,
        KeyCode::Backquote => 0xC0,
        KeyCode::Backslash => 0xDC,
        KeyCode::BracketLeft => 0xDB,
        KeyCode::BracketRight => 0xDD,
        KeyCode::Comma => 0xBC,
        KeyCode::Equal => 0xBB,
        KeyCode::IntlBackslash => 0xE2,
        KeyCode::Minus => 0xBD,
        KeyCode::Period => 0xBE,
        KeyCode::Quote => 0xDE,
        KeyCode::Semicolon => 0xBA,
        KeyCode::Slash => 0xBF,
        KeyCode::AltLeft => 0xA4,
        KeyCode::AltRight => 0xA5,
        KeyCode::Backspace => 0x08,
        KeyCode::CapsLock => 0x14,
        KeyCode::ContextMenu => 0x5D,
        KeyCode::ControlLeft => 0xA2,
        KeyCode::ControlRight => 0xA3,
        KeyCode::Enter => 0x0D,
        KeyCode::SuperLeft => 0x5B,
        KeyCode::SuperRight => 0x5C,
        KeyCode::ShiftLeft => 0xA0,
        KeyCode::ShiftRight => 0xA1,
        KeyCode::Space => 0x20,
        KeyCode::Tab => 0x09,
        KeyCode::Delete => 0x2E,
        KeyCode::End => 0x23,
        KeyCode::Home => 0x24,
        KeyCode::Insert => 0x2D,
        KeyCode::PageDown => 0x22,
        KeyCode::PageUp => 0x21,
        KeyCode::ArrowDown => 0x28,
        KeyCode::ArrowLeft => 0x25,
        KeyCode::ArrowRight => 0x27,
        KeyCode::ArrowUp => 0x26,
        KeyCode::NumLock => 0x90,
        KeyCode::Numpad0 => 0x60,
        KeyCode::Numpad1 => 0x61,
        KeyCode::Numpad2 => 0x62,
        KeyCode::Numpad3 => 0x63,
        KeyCode::Numpad4 => 0x64,
        KeyCode::Numpad5 => 0x65,
        KeyCode::Numpad6 => 0x66,
        KeyCode::Numpad7 => 0x67,
        KeyCode::Numpad8 => 0x68,
        KeyCode::Numpad9 => 0x69,
        KeyCode::NumpadAdd => 0x6B,
        KeyCode::NumpadDecimal => 0x6E,
        KeyCode::NumpadDivide => 0x6F,
        KeyCode::NumpadEnter => 0x0D,
        KeyCode::NumpadMultiply => 0x6A,
        KeyCode::NumpadSubtract => 0x6D,
        KeyCode::Escape => 0x1B,
        KeyCode::PrintScreen => 0x2C,
        KeyCode::ScrollLock => 0x91,
        KeyCode::Pause => 0x13,
        _ => return None,
    })
}
