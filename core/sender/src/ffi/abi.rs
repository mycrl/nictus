//! C ABI types and conversions to Nictus Core Rust types.

use std::{
    ffi::{CStr, CString, c_char, c_void},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{
    codec::VideoCodecId,
    input::{ButtonState, InputMessage, Key, KeyState, KeyboardEvent, MouseButton, MouseEvent},
    session::{
        IceCandidate, IceServer, MediaSessionConfig, MediaSessionState, SessionDescription,
        SessionDescriptionType, Signal, VideoResolution, VideoStreamConfig,
    },
};

pub const ABI_VERSION: u32 = 5;
pub const OPTION_USE_ADAPTER_LUID: u32 = 1;

/// Result of a local SDK operation or asynchronous session event.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum NictusCoreStatus {
    /// The operation completed successfully.
    Ok = 0,
    /// A pointer, identifier, or structure value is invalid.
    InvalidArgument = 1,
    /// The handle is not in the required lifecycle state.
    InvalidState = 2,
    /// The session or runtime is closed.
    Closed = 3,
    /// A pending operation was cancelled.
    Cancelled = 4,
    /// A reserved timeout status for API compatibility.
    Timeout = 5,
    /// The operation cannot make progress until the caller retries.
    WouldBlock = 6,
    /// A bounded queue has no capacity.
    QueueFull = 7,
    /// The peer rejected the operation.
    RemoteError = 8,
    /// A protocol payload is invalid.
    ProtocolError = 9,
    /// The SDK failed internally.
    InternalError = 10,
    /// The requested feature is unavailable.
    Unsupported = 11,
}

/// Runtime creation options.
#[repr(C)]
pub struct NictusCoreOptions {
    /// Size of the caller-provided structure in bytes.
    pub struct_size: u32,
    /// Maximum queued session commands. Zero selects the library default.
    pub command_capacity: u32,
    /// Runtime option flags.
    pub flags: u32,
    /// Reserved padding. Set to zero.
    pub reserved0: u32,
    /// Low 32 bits of the engine adapter LUID.
    pub adapter_luid_low: u32,
    /// Signed high 32 bits of the engine adapter LUID.
    pub adapter_luid_high: i32,
    /// Reserved for future ABI-compatible fields.
    pub reserved: [u64; 2],
}

/// Video codec identifier.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NictusCoreVideoCodec(pub i32);

impl NictusCoreVideoCodec {
    /// AOMedia AV1.
    pub const AV1: Self = Self(0);
    /// ITU-T H.264/AVC.
    pub const AVC: Self = Self(1);
    /// ITU-T H.265/HEVC.
    pub const HEVC: Self = Self(2);
}

impl From<VideoCodecId> for NictusCoreVideoCodec {
    fn from(codec: VideoCodecId) -> Self {
        match codec {
            VideoCodecId::AV1 => Self::AV1,
            VideoCodecId::AVC => Self::AVC,
            VideoCodecId::HEVC => Self::HEVC,
        }
    }
}

impl TryFrom<NictusCoreVideoCodec> for VideoCodecId {
    type Error = NictusCoreStatus;

    fn try_from(codec: NictusCoreVideoCodec) -> Result<Self, Self::Error> {
        match codec {
            NictusCoreVideoCodec::AV1 => Ok(Self::AV1),
            NictusCoreVideoCodec::AVC => Ok(Self::AVC),
            NictusCoreVideoCodec::HEVC => Ok(Self::HEVC),
            _ => Err(NictusCoreStatus::InvalidArgument),
        }
    }
}

/// Kind of event delivered to the application observer.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum NictusCoreEventKind {
    /// Empty event.
    None = 0,
    /// The media session completed asynchronous setup.
    Ready = 1,
    /// A typed WebRTC signal was produced.
    Signal = 2,
    /// The WebRTC connection state changed.
    State = 3,
    /// Remote keyboard or mouse input arrived.
    Input = 4,
    /// A shared engine texture slot may be reused.
    TextureReleased = 5,
    /// An asynchronous session operation failed.
    Error = 6,
    /// The session worker stopped.
    Closed = 7,
}

/// WebRTC connection state.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NictusCoreSessionState(pub i32);

impl NictusCoreSessionState {
    /// The peer connection has been created.
    pub const NEW: Self = Self(0);
    /// ICE or DTLS negotiation is in progress.
    pub const CONNECTING: Self = Self(1);
    /// Media and data can flow.
    pub const CONNECTED: Self = Self(2);
    /// Connectivity was temporarily lost.
    pub const DISCONNECTED: Self = Self(3);
    /// The connection failed.
    pub const FAILED: Self = Self(4);
    /// The connection closed.
    pub const CLOSED: Self = Self(5);
}

impl From<MediaSessionState> for NictusCoreSessionState {
    fn from(state: MediaSessionState) -> Self {
        match state {
            MediaSessionState::New => Self::NEW,
            MediaSessionState::Connecting => Self::CONNECTING,
            MediaSessionState::Connected => Self::CONNECTED,
            MediaSessionState::Disconnected => Self::DISCONNECTED,
            MediaSessionState::Failed => Self::FAILED,
            MediaSessionState::Closed => Self::CLOSED,
        }
    }
}

/// WebRTC signaling message kind.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NictusCoreSignalKind(pub i32);

impl NictusCoreSignalKind {
    /// One SDP offer.
    pub const OFFER: Self = Self(0);
    /// One SDP answer.
    pub const ANSWER: Self = Self(1);
    /// One ICE candidate.
    pub const ICE_CANDIDATE: Self = Self(2);
}

/// Session description kind carried by an offer or answer.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NictusCoreDescriptionType(pub i32);

impl NictusCoreDescriptionType {
    /// Initial proposal.
    pub const OFFER: Self = Self(0);
    /// Provisional answer.
    pub const PR_ANSWER: Self = Self(1);
    /// Final answer.
    pub const ANSWER: Self = Self(2);
    /// Roll back to the previous stable state.
    pub const ROLLBACK: Self = Self(3);
}

impl From<SessionDescriptionType> for NictusCoreDescriptionType {
    fn from(kind: SessionDescriptionType) -> Self {
        match kind {
            SessionDescriptionType::Offer => Self::OFFER,
            SessionDescriptionType::PrAnswer => Self::PR_ANSWER,
            SessionDescriptionType::Answer => Self::ANSWER,
            SessionDescriptionType::Rollback => Self::ROLLBACK,
        }
    }
}

impl TryFrom<NictusCoreDescriptionType> for SessionDescriptionType {
    type Error = NictusCoreStatus;

    fn try_from(kind: NictusCoreDescriptionType) -> Result<Self, Self::Error> {
        match kind {
            NictusCoreDescriptionType::OFFER => Ok(Self::Offer),
            NictusCoreDescriptionType::PR_ANSWER => Ok(Self::PrAnswer),
            NictusCoreDescriptionType::ANSWER => Ok(Self::Answer),
            NictusCoreDescriptionType::ROLLBACK => Ok(Self::Rollback),
            _ => Err(NictusCoreStatus::InvalidArgument),
        }
    }
}

/// Input event discriminator.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum NictusCoreInputKind {
    /// No input payload.
    None = 0,
    /// A keyboard transition.
    Keyboard = 1,
    /// Relative mouse movement.
    MouseMoveRelative = 2,
    /// Absolute mouse movement in normalized coordinates.
    MouseMoveAbsolute = 3,
    /// A mouse button transition.
    MouseButton = 4,
    /// A vertical mouse wheel event.
    MouseWheel = 5,
    /// A horizontal mouse wheel event.
    MouseHorizontalWheel = 6,
}

/// How the keyboard event identifies its key.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum NictusCoreKeyKind {
    /// No keyboard key.
    None = 0,
    /// Windows virtual-key code.
    Virtual = 1,
    /// Hardware scan code.
    Scan = 2,
}

/// Engine-selected video resolution.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NictusCoreVideoResolution {
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
}

/// Engine-selected video settings.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NictusCoreVideoSettings {
    /// Video codec identifier.
    pub codec: NictusCoreVideoCodec,
    /// Output resolution.
    pub resolution: NictusCoreVideoResolution,
    /// Maximum output frame rate.
    pub fps: u32,
    /// Minimum video bitrate in kilobits per second.
    pub min_bitrate_kbps: u32,
    /// Initial target video bitrate in kilobits per second.
    pub bitrate_kbps: u32,
    /// Maximum video bitrate in kilobits per second.
    pub max_bitrate_kbps: u32,
}

/// One STUN or TURN server.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NictusCoreIceServer {
    /// Array of NUL-terminated UTF-8 STUN or TURN URLs.
    pub urls: *const *const c_char,
    /// Number of entries in `urls`.
    pub urls_size: u64,
    /// Optional NUL-terminated UTF-8 TURN username.
    pub username: *const c_char,
    /// Optional NUL-terminated UTF-8 TURN credential.
    pub credential: *const c_char,
}

/// Application-owned description of one session.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NictusCoreSessionInfo {
    /// NUL-terminated UTF-8 opaque session identifier.
    pub id: *const c_char,
    /// Requested video settings.
    pub settings: NictusCoreVideoSettings,
    /// Optional array of ICE servers.
    pub ice_servers: *const NictusCoreIceServer,
    /// Number of entries in `ice_servers`.
    pub ice_servers_size: u64,
}

/// Complete raw-session creation configuration.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NictusCoreRawSessionConfig {
    /// Core session metadata and video settings.
    pub session: NictusCoreSessionInfo,
    /// Non-zero creates and advertises an outgoing audio track.
    pub audio_enabled: u8,
    /// Non-zero creates and emits the initial local WebRTC offer.
    pub active_offer: u8,
}

/// One SDP offer or answer.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NictusCoreSessionDescription {
    /// Session description kind.
    pub kind: NictusCoreDescriptionType,
    /// NUL-terminated UTF-8 SDP text.
    pub sdp: *const c_char,
}

/// One ICE candidate.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NictusCoreIceCandidate {
    /// NUL-terminated UTF-8 candidate attribute.
    pub candidate: *const c_char,
    /// NUL-terminated UTF-8 media section identifier.
    pub sdp_mid: *const c_char,
    /// Zero-based media section index.
    pub sdp_mline_index: u8,
}

/// One WebRTC signaling message.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NictusCoreSignal {
    /// Signaling message kind.
    pub kind: NictusCoreSignalKind,
    /// Offer or answer payload.
    pub description: NictusCoreSessionDescription,
    /// ICE candidate payload.
    pub ice_candidate: NictusCoreIceCandidate,
}

/// One typed keyboard or mouse event.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NictusCoreInputEvent {
    /// Input event discriminator.
    pub kind: i32,
    /// Keyboard key discriminator.
    pub key_kind: i32,
    /// Virtual-key or scan code.
    pub key_code: u16,
    /// Whether a scan code is extended.
    pub extended: u8,
    /// Zero for release, one for press.
    pub keyboard_state: i32,
    /// Mouse button identifier.
    pub mouse_button: i32,
    /// Zero for release, one for press.
    pub mouse_state: i32,
    /// Relative horizontal movement.
    pub dx: i32,
    /// Relative vertical movement.
    pub dy: i32,
    /// Normalized horizontal position.
    pub x: u16,
    /// Normalized vertical position.
    pub y: u16,
    /// Wheel delta.
    pub wheel: i32,
    /// Milliseconds since the Unix epoch recorded when this C event was
    /// produced from the Rust input message.
    pub timestamp_ms: i64,
}

impl From<InputMessage> for NictusCoreInputEvent {
    fn from(message: InputMessage) -> Self {
        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
            .unwrap_or_default();

        let mut event: Self = match message {
            InputMessage::Keyboard(message) => message.into(),
            InputMessage::Mouse(message) => message.into(),
        };

        event.timestamp_ms = timestamp_ms;

        event
    }
}

impl From<KeyboardEvent> for NictusCoreInputEvent {
    fn from(message: KeyboardEvent) -> Self {
        let mut event = Self {
            kind: NictusCoreInputKind::Keyboard as i32,
            keyboard_state: match message.state() {
                KeyState::Down => 1,
                KeyState::Up => 0,
            },
            timestamp_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
                .unwrap_or_default(),
            ..Self::default()
        };

        match message.key() {
            Key::Virtual(key) => {
                event.key_kind = NictusCoreKeyKind::Virtual as i32;
                event.key_code = key.get();
            }
            Key::Scan(code) => {
                event.key_kind = NictusCoreKeyKind::Scan as i32;
                event.key_code = code.code();
                event.extended = u8::from(code.is_extended());
            }
        }

        event
    }
}

impl From<MouseEvent> for NictusCoreInputEvent {
    fn from(message: MouseEvent) -> Self {
        let mut event = Self {
            timestamp_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
                .unwrap_or_default(),
            ..Self::default()
        };

        match message {
            MouseEvent::MoveRelative { dx, dy } => {
                event.kind = NictusCoreInputKind::MouseMoveRelative as i32;
                event.dx = dx;
                event.dy = dy;
            }
            MouseEvent::MoveAbsolute { x, y } => {
                event.kind = NictusCoreInputKind::MouseMoveAbsolute as i32;
                event.x = x;
                event.y = y;
            }
            MouseEvent::Button { button, state } => {
                event.kind = NictusCoreInputKind::MouseButton as i32;
                event.mouse_button = match button {
                    MouseButton::Left => 1,
                    MouseButton::Right => 2,
                    MouseButton::Middle => 3,
                    MouseButton::X1 => 4,
                    MouseButton::X2 => 5,
                };
                event.mouse_state = match state {
                    ButtonState::Down => 1,
                    ButtonState::Up => 0,
                };
            }
            MouseEvent::Wheel { delta } => {
                event.kind = NictusCoreInputKind::MouseWheel as i32;
                event.wheel = delta;
            }
            MouseEvent::HorizontalWheel { delta } => {
                event.kind = NictusCoreInputKind::MouseHorizontalWheel as i32;
                event.wheel = delta;
            }
        }

        event
    }
}

/// One borrowed event delivered to the application observer.
///
/// The value and every pointer it carries are valid only for the duration of
/// the observer callback. Applications that retain `message`, SDP text,
/// candidate strings, or media identifiers must copy them before returning.
/// `slot_id` identifies the engine texture slot whose GPU consumers have all
/// released their references.
#[repr(C)]
pub struct NictusCoreEvent {
    /// Event discriminator.
    pub kind: NictusCoreEventKind,
    /// Event status.
    pub status: NictusCoreStatus,
    /// Engine texture slot whose GPU consumer released it, for
    /// [`NictusCoreEventKind::TextureReleased`].
    pub slot_id: u64,
    /// Optional borrowed NUL-terminated diagnostic string.
    pub message: *const c_char,
    /// Typed input payload.
    pub input: NictusCoreInputEvent,
    /// Current connection state.
    pub state: NictusCoreSessionState,
    /// Typed signaling payload.
    pub signal: NictusCoreSignal,
    /// Reserved for future ABI-compatible fields.
    pub reserved: [u64; 4],
}

type EventCallback = unsafe extern "C" fn(*mut c_void, *const NictusCoreEvent);

/// Observer installed on a native media-session handle.
#[repr(C)]
pub struct NictusCoreObserver {
    /// Size of the caller-provided structure in bytes.
    pub struct_size: u32,
    /// Application-owned callback context.
    pub context: *mut c_void,
    /// Callback invoked by asynchronous session events.
    ///
    /// It may run on SDK worker threads and receives a borrowed
    /// [`NictusCoreEvent`]. The callback must not unwind across the FFI
    /// boundary and must return promptly.
    pub on_event: Option<EventCallback>,
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<NictusCoreStatus>() == 4);
    assert!(std::mem::size_of::<NictusCoreOptions>() == 40);
    assert!(std::mem::size_of::<NictusCoreObserver>() == 24);
    assert!(std::mem::size_of::<NictusCoreVideoSettings>() == 28);
    assert!(std::mem::size_of::<NictusCoreIceServer>() == 32);
    assert!(std::mem::size_of::<NictusCoreSessionInfo>() == 56);
    assert!(std::mem::size_of::<NictusCoreRawSessionConfig>() == 64);
    assert!(std::mem::size_of::<NictusCoreSessionDescription>() == 16);
    assert!(std::mem::size_of::<NictusCoreIceCandidate>() == 24);
    assert!(std::mem::size_of::<NictusCoreSignal>() == 48);
    assert!(std::mem::size_of::<NictusCoreInputEvent>() == 48);
    assert!(std::mem::size_of::<NictusCoreEvent>() == 160);
};

impl TryFrom<NictusCoreRawSessionConfig> for MediaSessionConfig {
    type Error = NictusCoreStatus;

    fn try_from(config: NictusCoreRawSessionConfig) -> Result<Self, Self::Error> {
        let info = config.session;
        let video = VideoStreamConfig {
            codec: info.settings.codec.try_into()?,
            resolution: VideoResolution {
                width: info.settings.resolution.width,
                height: info.settings.resolution.height,
            },
            fps: info.settings.fps,
            min_bitrate_kbps: info.settings.min_bitrate_kbps,
            bitrate_kbps: info.settings.bitrate_kbps,
            max_bitrate_kbps: info.settings.max_bitrate_kbps,
        };

        if info.ice_servers_size > usize::MAX as u64 {
            return Err(NictusCoreStatus::InvalidArgument);
        }

        if info.ice_servers_size != 0 && info.ice_servers.is_null() {
            return Err(NictusCoreStatus::InvalidArgument);
        }

        let mut ice_servers = Vec::with_capacity(info.ice_servers_size as usize);
        if info.ice_servers_size != 0 {
            let servers = unsafe {
                std::slice::from_raw_parts(info.ice_servers, info.ice_servers_size as usize)
            };

            for server in servers {
                if server.urls_size > usize::MAX as u64 {
                    return Err(NictusCoreStatus::InvalidArgument);
                }

                if server.urls_size != 0 && server.urls.is_null() {
                    return Err(NictusCoreStatus::InvalidArgument);
                }

                let mut urls = Vec::with_capacity(server.urls_size as usize);
                if server.urls_size != 0 {
                    let values = unsafe {
                        std::slice::from_raw_parts(server.urls, server.urls_size as usize)
                    };

                    for value in values {
                        urls.push(read_c_string(*value)?);
                    }
                }

                ice_servers.push(IceServer {
                    urls,
                    username: read_optional_c_string(server.username)?,
                    credential: read_optional_c_string(server.credential)?,
                });
            }
        }

        let mut session = MediaSessionConfig::new(read_c_string(info.id)?, video);
        session.audio_enabled = config.audio_enabled != 0;
        session.active_offer = config.active_offer != 0;
        session.ice_servers = ice_servers;

        Ok(session)
    }
}

impl TryFrom<NictusCoreSignal> for Signal {
    type Error = NictusCoreStatus;

    fn try_from(signal: NictusCoreSignal) -> Result<Self, Self::Error> {
        match signal.kind {
            NictusCoreSignalKind::OFFER | NictusCoreSignalKind::ANSWER => {
                let description = SessionDescription {
                    kind: signal.description.kind.try_into()?,
                    sdp: read_c_string(signal.description.sdp)?,
                };

                if signal.kind == NictusCoreSignalKind::OFFER {
                    Ok(Self::Offer(description))
                } else {
                    Ok(Self::Answer(description))
                }
            }
            NictusCoreSignalKind::ICE_CANDIDATE => Ok(Self::IceCandidate(IceCandidate {
                candidate: read_c_string(signal.ice_candidate.candidate)?,
                sdp_mid: read_c_string(signal.ice_candidate.sdp_mid)?,
                sdp_mline_index: signal.ice_candidate.sdp_mline_index,
            })),
            _ => Err(NictusCoreStatus::InvalidArgument),
        }
    }
}

pub(super) struct NativeSignalBacking {
    kind: NictusCoreSignalKind,
    description_kind: NictusCoreDescriptionType,
    sdp: CString,
    candidate: CString,
    sdp_mid: CString,
    sdp_mline_index: u8,
}

impl From<&Signal> for NativeSignalBacking {
    fn from(signal: &Signal) -> Self {
        match signal {
            Signal::Offer(description) => Self {
                kind: NictusCoreSignalKind::OFFER,
                description_kind: description.kind.into(),
                sdp: sanitize_c_string(&description.sdp),
                candidate: CString::default(),
                sdp_mid: CString::default(),
                sdp_mline_index: 0,
            },
            Signal::Answer(description) => Self {
                kind: NictusCoreSignalKind::ANSWER,
                description_kind: description.kind.into(),
                sdp: sanitize_c_string(&description.sdp),
                candidate: CString::default(),
                sdp_mid: CString::default(),
                sdp_mline_index: 0,
            },
            Signal::IceCandidate(candidate) => Self {
                kind: NictusCoreSignalKind::ICE_CANDIDATE,
                description_kind: NictusCoreDescriptionType::OFFER,
                sdp: CString::default(),
                candidate: sanitize_c_string(&candidate.candidate),
                sdp_mid: sanitize_c_string(&candidate.sdp_mid),
                sdp_mline_index: candidate.sdp_mline_index,
            },
        }
    }
}

impl NativeSignalBacking {
    pub fn native(&self) -> NictusCoreSignal {
        NictusCoreSignal {
            kind: self.kind,
            description: NictusCoreSessionDescription {
                kind: self.description_kind,
                sdp: self.sdp.as_ptr(),
            },
            ice_candidate: NictusCoreIceCandidate {
                candidate: self.candidate.as_ptr(),
                sdp_mid: self.sdp_mid.as_ptr(),
                sdp_mline_index: self.sdp_mline_index,
            },
        }
    }
}

fn sanitize_c_string(value: &str) -> CString {
    CString::new(value.replace('\0', "\\0")).expect("sanitized string contains no NUL")
}

fn read_c_string(value: *const c_char) -> Result<String, NictusCoreStatus> {
    if value.is_null() {
        return Err(NictusCoreStatus::InvalidArgument);
    }

    unsafe { CStr::from_ptr(value) }
        .to_str()
        .map(str::to_owned)
        .map_err(|_| NictusCoreStatus::InvalidArgument)
}

fn read_optional_c_string(value: *const c_char) -> Result<Option<String>, NictusCoreStatus> {
    if value.is_null() {
        Ok(None)
    } else {
        read_c_string(value).map(Some)
    }
}
