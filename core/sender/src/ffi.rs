//! Stable C ABI for the native sender SDK.

use std::{
    collections::HashMap,
    ffi::{CString, c_char, c_void},
    ptr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{SystemTime, UNIX_EPOCH},
};

use parking_lot::Mutex;
use serde::Deserialize;
use tokio::sync::{mpsc, watch};
use windows::{
    Win32::{
        Foundation::HANDLE,
        Graphics::{
            Direct3D11::{
                ID3D11Device1, ID3D11Device5, ID3D11DeviceContext4, ID3D11Fence, ID3D11Texture2D,
            },
            Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM},
        },
    },
    core::Interface,
};

use crate::{
    Nictus,
    codec::AudioFrame,
    hal::{
        AdapterLuid, Graphics, TextureFormat,
        texture_slots::{DEFAULT_VIDEO_SLOT_COUNT, TextureSlots},
    },
    input::{ButtonState, InputMessage, Key, KeyState, KeyboardEvent, MouseButton, MouseEvent},
    session::{
        MediaSession, MediaSessionConfig, MediaSessionSignaling, MediaSessionState, SessionInfo,
        Signal,
    },
};

const ABI_VERSION: u32 = 1;
const JSON_API_VERSION: u32 = 1;
const DEFAULT_COMMAND_CAPACITY: usize = 64;
const OPTION_USE_ADAPTER_LUID: u32 = 1;
const AUDIO_SAMPLE_RATE: usize = 48_000;
const AUDIO_CHANNELS: usize = 2;
const AUDIO_FRAMES: usize = 480;

/// Result of a local SDK operation or asynchronous session event.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum NictusCoreStatus {
    /// The operation completed successfully.
    Ok = 0,
    /// A pointer, length, identifier, or JSON payload is invalid.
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

/// Kind of event delivered to the application observer.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum NictusCoreEventKind {
    /// Empty event.
    None = 0,
    /// The media session completed asynchronous setup.
    Ready = 1,
    /// A UTF-8 JSON WebRTC signal was produced.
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

/// WebRTC connection state reported by the media session.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum NictusCoreSessionState {
    /// The peer connection has been created.
    New = 0,
    /// ICE or DTLS negotiation is in progress.
    Connecting = 1,
    /// Media and data can flow.
    Connected = 2,
    /// Connectivity was temporarily lost.
    Disconnected = 3,
    /// The connection failed.
    Failed = 4,
    /// The connection closed.
    Closed = 5,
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

/// A typed input payload delivered on the game-thread event stream.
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
    /// Milliseconds since the Unix epoch when the event was received.
    pub timestamp_ms: i64,
}

/// One borrowed event delivered to the application observer.
#[repr(C)]
pub struct NictusCoreEvent {
    /// Event discriminator.
    pub kind: NictusCoreEventKind,
    /// Event status.
    pub status: NictusCoreStatus,
    /// Shared texture slot for [`NictusCoreEventKind::TextureReleased`].
    pub slot_id: u64,
    /// Borrowed UTF-8 JSON or raw payload.
    pub data: *const u8,
    /// Exact payload length.
    pub data_size: u64,
    /// Optional borrowed NUL-terminated diagnostic string.
    pub message: *const c_char,
    /// Typed input payload.
    pub input: NictusCoreInputEvent,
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
    pub on_event: Option<EventCallback>,
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<NictusCoreStatus>() == 4);
    assert!(std::mem::size_of::<NictusCoreOptions>() == 40);
    assert!(std::mem::size_of::<NictusCoreObserver>() == 24);
    assert!(std::mem::size_of::<NictusCoreInputEvent>() == 48);
    assert!(std::mem::size_of::<NictusCoreEvent>() == 120);
};

struct CoreObserver {
    context: *mut c_void,
    callback: EventCallback,
    lock: Mutex<()>,
}

unsafe impl Send for CoreObserver {}

unsafe impl Sync for CoreObserver {}

impl CoreObserver {
    fn emit(&self, event: EventPayload) {
        let _guard = self.lock.lock();
        let message = event
            .message
            .as_ref()
            .map(|message| message.replace('\0', "\\0"))
            .and_then(|message| CString::new(message).ok());
        let native = NictusCoreEvent {
            kind: event.kind,
            status: event.status,
            slot_id: event.slot_id,
            data: if event.data.is_empty() {
                ptr::null()
            } else {
                event.data.as_ptr()
            },
            data_size: event.data.len() as u64,
            message: message
                .as_ref()
                .map_or(ptr::null(), |message| message.as_ptr()),
            input: event.input,
            reserved: [0; 4],
        };

        unsafe {
            (self.callback)(self.context, &native);
        }
    }

    fn emit_error(&self, status: NictusCoreStatus, message: impl Into<String>) {
        self.emit(EventPayload::new(NictusCoreEventKind::Error, status).with_message(message));
    }
}

#[derive(Clone)]
struct EventPayload {
    kind: NictusCoreEventKind,
    status: NictusCoreStatus,
    slot_id: u64,
    data: Vec<u8>,
    message: Option<String>,
    input: NictusCoreInputEvent,
}

impl EventPayload {
    fn new(kind: NictusCoreEventKind, status: NictusCoreStatus) -> Self {
        Self {
            kind,
            status,
            slot_id: 0,
            data: Vec::new(),
            message: None,
            input: NictusCoreInputEvent::default(),
        }
    }

    fn with_json<T: serde::Serialize>(mut self, value: &T) -> Self {
        match serde_json::to_vec(value) {
            Ok(json) => self.data = json,
            Err(error) => {
                self.status = NictusCoreStatus::InternalError;
                self.message = Some(format!("failed to serialize session event: {error}"));
            }
        }

        self
    }

    fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }
}

/// Opaque process-level SDK runtime.
pub struct NictusCoreRuntime {
    nictus: Arc<Nictus>,
}

/// Opaque one-session media handle.
pub struct NictusCoreSession {
    commands: mpsc::Sender<SessionCommand>,
    close: watch::Sender<bool>,
    worker: Mutex<Option<JoinHandle<()>>>,
    closing: AtomicBool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionConfig {
    session: SessionInfo,
    #[serde(default)]
    audio_enabled: bool,
}

enum SessionCommand {
    Start,
    Signal(String),
    BindTexture {
        slot_id: u64,
        handle: usize,
        format: u32,
        width: u32,
        height: u32,
        array_index: u32,
    },
    BindFence {
        handle: usize,
    },
    SubmitVideo {
        slot_id: u64,
        wait_value: u64,
        release_value: u64,
        timestamp_ns: u64,
    },
    SubmitAudio(AudioFrame),
}

struct SessionSignaling {
    observer: Arc<CoreObserver>,
}

impl MediaSessionSignaling for SessionSignaling {
    fn on_signal(&self, signal: Signal) {
        self.observer.emit(
            EventPayload::new(NictusCoreEventKind::Signal, NictusCoreStatus::Ok).with_json(&signal),
        );
    }

    fn on_state_change(&self, state: MediaSessionState) {
        let state = match state {
            MediaSessionState::New => NictusCoreSessionState::New,
            MediaSessionState::Connecting => NictusCoreSessionState::Connecting,
            MediaSessionState::Connected => NictusCoreSessionState::Connected,
            MediaSessionState::Disconnected => NictusCoreSessionState::Disconnected,
            MediaSessionState::Failed => NictusCoreSessionState::Failed,
            MediaSessionState::Closed => NictusCoreSessionState::Closed,
        };

        self.observer.emit(
            EventPayload::new(NictusCoreEventKind::State, NictusCoreStatus::Ok)
                .with_json(&(state as i32)),
        );
    }

    fn on_error(&self, message: &str) {
        self.observer
            .emit_error(NictusCoreStatus::InternalError, message);
    }
}

struct SharedTexture {
    texture: ID3D11Texture2D,
}

struct SharedFence {
    fence: ID3D11Fence,
}

struct SessionVideoTimestamps {
    origin_us: Option<i64>,
    last_us: i64,
}

impl SessionVideoTimestamps {
    fn new() -> Self {
        Self {
            origin_us: None,
            last_us: 0,
        }
    }

    fn absolute_us(&mut self, timestamp_ns: u64) -> u64 {
        let now_us = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_micros() as i64)
            .unwrap_or_default();
        let source_us = (timestamp_ns / 1_000).min(i64::MAX as u64) as i64;
        let origin = *self
            .origin_us
            .get_or_insert_with(|| now_us.saturating_sub(source_us));

        self.last_us = origin
            .saturating_add(source_us)
            .max(self.last_us.saturating_add(1));

        self.last_us.max(0) as u64
    }
}

/// Returns the C ABI version implemented by the loaded library.
#[unsafe(no_mangle)]
pub extern "C" fn nictus_core_get_abi_version() -> u32 {
    ABI_VERSION
}

/// Returns the JSON contract version implemented by the loaded library.
#[unsafe(no_mangle)]
pub extern "C" fn nictus_core_get_json_api_version() -> u32 {
    JSON_API_VERSION
}

/// Initializes process-wide Nictus media state.
#[unsafe(no_mangle)]
pub extern "C" fn nictus_core_initialize() -> NictusCoreStatus {
    if crate::initialize() {
        NictusCoreStatus::Ok
    } else {
        NictusCoreStatus::InternalError
    }
}

/// Releases process-wide Nictus media state.
///
/// Every runtime and session must be destroyed before this function returns.
#[unsafe(no_mangle)]
pub extern "C" fn nictus_core_shutdown() {
    crate::shutdown();
}

/// Initializes runtime options with defaults.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_options_init(options: *mut NictusCoreOptions) {
    if let Some(options) = unsafe { options.as_mut() } {
        *options = NictusCoreOptions {
            struct_size: std::mem::size_of::<NictusCoreOptions>() as u32,
            command_capacity: 0,
            flags: 0,
            reserved0: 0,
            adapter_luid_low: 0,
            adapter_luid_high: 0,
            reserved: [0; 2],
        };
    }
}

unsafe fn read_options(
    options: *const NictusCoreOptions,
) -> Result<(usize, Option<AdapterLuid>), NictusCoreStatus> {
    let Some(options) = (unsafe { options.as_ref() }) else {
        return Ok((DEFAULT_COMMAND_CAPACITY, None));
    };
    if options.struct_size < 24 {
        return Err(NictusCoreStatus::InvalidArgument);
    }

    let capacity = if options.command_capacity == 0 {
        DEFAULT_COMMAND_CAPACITY
    } else {
        options.command_capacity as usize
    };
    let adapter = (options.flags & OPTION_USE_ADAPTER_LUID != 0)
        .then(|| AdapterLuid::new(options.adapter_luid_low, options.adapter_luid_high));

    Ok((capacity, adapter))
}

unsafe fn read_observer(
    observer: *const NictusCoreObserver,
) -> Result<Arc<CoreObserver>, NictusCoreStatus> {
    let Some(observer) = (unsafe { observer.as_ref() }) else {
        return Err(NictusCoreStatus::InvalidArgument);
    };
    if observer.struct_size < std::mem::size_of::<NictusCoreObserver>() as u32 {
        return Err(NictusCoreStatus::InvalidArgument);
    }
    let Some(callback) = observer.on_event else {
        return Err(NictusCoreStatus::InvalidArgument);
    };

    Ok(Arc::new(CoreObserver {
        context: observer.context,
        callback,
        lock: Mutex::new(()),
    }))
}

unsafe fn read_bytes<'a>(
    data: *const u8,
    size: u64,
    allow_empty: bool,
) -> Result<&'a [u8], NictusCoreStatus> {
    if size > usize::MAX as u64 || (!allow_empty && size == 0) {
        return Err(NictusCoreStatus::InvalidArgument);
    }
    if size != 0 && data.is_null() {
        return Err(NictusCoreStatus::InvalidArgument);
    }

    Ok(if size == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(data, size as usize) }
    })
}

/// Creates the process-level Nictus media runtime.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_runtime_create(
    options: *const NictusCoreOptions,
    out_runtime: *mut *mut NictusCoreRuntime,
) -> NictusCoreStatus {
    if out_runtime.is_null() {
        return NictusCoreStatus::InvalidArgument;
    }
    unsafe {
        *out_runtime = ptr::null_mut();
    }

    let (_, adapter) = match unsafe { read_options(options) } {
        Ok(options) => options,
        Err(status) => return status,
    };
    if nictus_core_initialize() != NictusCoreStatus::Ok {
        return NictusCoreStatus::InternalError;
    }
    let nictus = match adapter {
        Some(adapter) => Nictus::new_for_adapter(adapter),
        None => Nictus::new(),
    };
    let Ok(nictus) = nictus else {
        return NictusCoreStatus::InternalError;
    };
    let runtime = Box::new(NictusCoreRuntime {
        nictus: Arc::new(nictus),
    });

    unsafe {
        *out_runtime = Box::into_raw(runtime);
    }

    NictusCoreStatus::Ok
}

/// Destroys a runtime handle.
///
/// Existing sessions retain their own shared runtime and remain valid. Destroy
/// every session before stopping the process-level SDK.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_runtime_destroy(runtime: *mut NictusCoreRuntime) {
    if !runtime.is_null() {
        unsafe {
            drop(Box::from_raw(runtime));
        }
    }
}

/// Creates one asynchronous media session.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_session_create(
    runtime: *const NictusCoreRuntime,
    config_json: *const u8,
    config_json_size: u64,
    options: *const NictusCoreOptions,
    observer: *const NictusCoreObserver,
    out_session: *mut *mut NictusCoreSession,
) -> NictusCoreStatus {
    if out_session.is_null() {
        return NictusCoreStatus::InvalidArgument;
    }
    unsafe {
        *out_session = ptr::null_mut();
    }
    let Some(runtime) = (unsafe { runtime.as_ref() }) else {
        return NictusCoreStatus::InvalidArgument;
    };
    let bytes = match unsafe { read_bytes(config_json, config_json_size, false) } {
        Ok(bytes) => bytes,
        Err(status) => return status,
    };
    let config = match serde_json::from_slice::<SessionConfig>(bytes) {
        Ok(config) => config,
        Err(_) => return NictusCoreStatus::InvalidArgument,
    };
    let (capacity, _) = match unsafe { read_options(options) } {
        Ok(options) => options,
        Err(status) => return status,
    };
    let observer = match unsafe { read_observer(observer) } {
        Ok(observer) => observer,
        Err(status) => return status,
    };
    let (commands, command_rx) = mpsc::channel(capacity.max(1));
    let (close, close_rx) = watch::channel(false);
    let worker_observer = observer.clone();
    let nictus = runtime.nictus.clone();

    let worker = match thread::Builder::new()
        .name("nictus-core-session".to_owned())
        .spawn(move || {
            SessionWorker::run(nictus, config, worker_observer, command_rx, close_rx);
        }) {
        Ok(worker) => worker,
        Err(error) => {
            observer.emit_error(
                NictusCoreStatus::InternalError,
                format!("failed to start session worker: {error}"),
            );

            return NictusCoreStatus::InternalError;
        }
    };
    let session = Box::new(NictusCoreSession {
        commands,
        close,
        worker: Mutex::new(Some(worker)),
        closing: AtomicBool::new(false),
    });

    unsafe {
        *out_session = Box::into_raw(session);
    }

    NictusCoreStatus::Ok
}

fn enqueue_command(session: *const NictusCoreSession, command: SessionCommand) -> NictusCoreStatus {
    let Some(session) = (unsafe { session.as_ref() }) else {
        return NictusCoreStatus::InvalidArgument;
    };
    if session.closing.load(Ordering::Acquire) {
        return NictusCoreStatus::Closed;
    }

    match session.commands.try_send(command) {
        Ok(()) => NictusCoreStatus::Ok,
        Err(mpsc::error::TrySendError::Full(_)) => NictusCoreStatus::QueueFull,
        Err(mpsc::error::TrySendError::Closed(_)) => NictusCoreStatus::Closed,
    }
}

/// Starts WebRTC offer generation for a session.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_session_start(
    session: *const NictusCoreSession,
) -> NictusCoreStatus {
    enqueue_command(session, SessionCommand::Start)
}

/// Supplies one UTF-8 JSON WebRTC signal to a session.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_session_receive_signal(
    session: *const NictusCoreSession,
    signal_json: *const u8,
    signal_json_size: u64,
) -> NictusCoreStatus {
    let bytes = match unsafe { read_bytes(signal_json, signal_json_size, false) } {
        Ok(bytes) => bytes,
        Err(status) => return status,
    };
    let Ok(signal) = std::str::from_utf8(bytes) else {
        return NictusCoreStatus::InvalidArgument;
    };

    enqueue_command(session, SessionCommand::Signal(signal.to_owned()))
}

/// Opens one shared D3D11-compatible texture for a session.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_session_bind_texture(
    session: *const NictusCoreSession,
    slot_id: u64,
    shared_handle: u64,
    format: u32,
    width: u32,
    height: u32,
    array_index: u32,
) -> NictusCoreStatus {
    if slot_id == 0 || shared_handle == 0 || width == 0 || height == 0 {
        return NictusCoreStatus::InvalidArgument;
    }

    enqueue_command(
        session,
        SessionCommand::BindTexture {
            slot_id,
            handle: shared_handle as usize,
            format,
            width,
            height,
            array_index,
        },
    )
}

/// Opens one shared fence for source-write and conversion-release signaling.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_session_bind_fence(
    session: *const NictusCoreSession,
    shared_handle: u64,
) -> NictusCoreStatus {
    if shared_handle == 0 {
        return NictusCoreStatus::InvalidArgument;
    }

    enqueue_command(
        session,
        SessionCommand::BindFence {
            handle: shared_handle as usize,
        },
    )
}

/// Submits one shared texture that the engine has finished writing.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_session_submit_video(
    session: *const NictusCoreSession,
    slot_id: u64,
    wait_fence_value: u64,
    release_fence_value: u64,
    timestamp_ns: u64,
) -> NictusCoreStatus {
    if slot_id == 0 || release_fence_value <= wait_fence_value {
        return NictusCoreStatus::InvalidArgument;
    }

    enqueue_command(
        session,
        SessionCommand::SubmitVideo {
            slot_id,
            wait_value: wait_fence_value,
            release_value: release_fence_value,
            timestamp_ns,
        },
    )
}

/// Submits one 48 kHz stereo 10 ms interleaved float32 audio block.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_session_submit_audio_f32(
    session: *const NictusCoreSession,
    samples: *const f32,
    sample_count: u64,
    timestamp_ms: i64,
) -> NictusCoreStatus {
    let expected = AUDIO_FRAMES * AUDIO_CHANNELS;
    if sample_count != expected as u64 || samples.is_null() {
        return NictusCoreStatus::InvalidArgument;
    }
    let input = unsafe { std::slice::from_raw_parts(samples, expected) };
    let samples = input
        .iter()
        .map(|sample| (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16)
        .collect();

    enqueue_command(
        session,
        SessionCommand::SubmitAudio(AudioFrame {
            frames: AUDIO_FRAMES,
            channels: AUDIO_CHANNELS,
            sample_rate: AUDIO_SAMPLE_RATE as i32,
            timestamp_ms,
            samples,
        }),
    )
}

fn request_close(session: &NictusCoreSession) {
    if !session.closing.swap(true, Ordering::AcqRel) {
        let _ = session.close.send(true);
    }
}

/// Requests asynchronous session closure.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_session_close(session: *mut NictusCoreSession) {
    if let Some(session) = unsafe { session.as_ref() } {
        request_close(session);
    }
}

/// Closes and releases one session handle.
///
/// This function waits for the session worker and all active callbacks to stop.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_session_destroy(session: *mut NictusCoreSession) {
    if session.is_null() {
        return;
    }
    let session = unsafe { Box::from_raw(session) };
    request_close(&session);

    if let Some(worker) = session.worker.lock().take() {
        let _ = worker.join();
    }
}

struct SessionWorker;

impl SessionWorker {
    fn run(
        nictus: Arc<Nictus>,
        config: SessionConfig,
        observer: Arc<CoreObserver>,
        mut commands: mpsc::Receiver<SessionCommand>,
        mut close: watch::Receiver<bool>,
    ) {
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(error) => {
                observer.emit_error(
                    NictusCoreStatus::InternalError,
                    format!("failed to create session runtime: {error}"),
                );

                return;
            }
        };

        runtime.block_on(async move {
            let mut media_config = MediaSessionConfig::new();
            media_config.audio_enabled = config.audio_enabled;
            let signaling = SessionSignaling {
                observer: observer.clone(),
            };
            let media = match nictus
                .create_media_session(media_config, config.session.clone(), signaling)
                .await
            {
                Ok(media) => media,
                Err(error) => {
                    observer.emit_error(
                        NictusCoreStatus::InternalError,
                        format!("failed to create media session: {error}"),
                    );
                    observer.emit(EventPayload::new(
                        NictusCoreEventKind::Closed,
                        NictusCoreStatus::Closed,
                    ));

                    return;
                }
            };
            let input_observer = observer.clone();

            media.set_input_handler(move |message| {
                input_observer.emit(EventPayload {
                    kind: NictusCoreEventKind::Input,
                    status: NictusCoreStatus::Ok,
                    input: input_event(message),
                    ..EventPayload::new(NictusCoreEventKind::Input, NictusCoreStatus::Ok)
                });
            });

            let mut state = match SessionRuntime::new(media) {
                Ok(state) => state,
                Err(error) => {
                    observer.emit_error(
                        NictusCoreStatus::InternalError,
                        format!("failed to create shared video converter: {error}"),
                    );
                    observer.emit(EventPayload::new(
                        NictusCoreEventKind::Closed,
                        NictusCoreStatus::Closed,
                    ));

                    return;
                }
            };

            observer.emit(EventPayload::new(
                NictusCoreEventKind::Ready,
                NictusCoreStatus::Ok,
            ));

            loop {
                tokio::select! {
                    changed = close.changed() => {
                        let _ = changed;

                        break;
                    }
                    command = commands.recv() => {
                        let Some(command) = command else {
                            break;
                        };

                        state.execute(command, &observer).await;
                    }
                }
            }

            observer.emit(EventPayload::new(
                NictusCoreEventKind::Closed,
                NictusCoreStatus::Closed,
            ));
        });
    }
}

struct SessionRuntime {
    media: MediaSession,
    slots: TextureSlots,
    textures: HashMap<u64, SharedTexture>,
    fence: Option<SharedFence>,
    timestamps: SessionVideoTimestamps,
}

impl SessionRuntime {
    fn new(media: MediaSession) -> Result<Self, crate::hal::GraphicsError> {
        let resolution = media.session().settings.resolution;
        let slots = TextureSlots::new(
            media.graphics().clone(),
            resolution.width,
            resolution.height,
            TextureFormat::NV12,
            DEFAULT_VIDEO_SLOT_COUNT,
        )?;

        Ok(Self {
            media,
            slots,
            textures: HashMap::new(),
            fence: None,
            timestamps: SessionVideoTimestamps::new(),
        })
    }

    async fn execute(&mut self, command: SessionCommand, observer: &CoreObserver) {
        match command {
            SessionCommand::Start => {
                if let Err(error) = self.media.start().await {
                    observer.emit_error(
                        NictusCoreStatus::InternalError,
                        format!("failed to start media session: {error}"),
                    );
                }
            }
            SessionCommand::Signal(json) => {
                let signal = match serde_json::from_str::<Signal>(&json) {
                    Ok(signal) => signal,
                    Err(error) => {
                        observer.emit_error(
                            NictusCoreStatus::InvalidArgument,
                            format!("invalid signal JSON: {error}"),
                        );

                        return;
                    }
                };

                if let Err(error) = self.media.on_signal(signal).await {
                    observer.emit_error(
                        NictusCoreStatus::InternalError,
                        format!("failed to apply signal: {error}"),
                    );
                }
            }
            SessionCommand::BindTexture {
                slot_id,
                handle,
                format,
                width,
                height,
                array_index,
            } => {
                if array_index != 0 {
                    observer.emit_error(
                        NictusCoreStatus::Unsupported,
                        "texture-array slots are not supported",
                    );

                    return;
                }

                match open_shared_texture(self.media.graphics(), handle, format, width, height) {
                    Ok(texture) => {
                        self.textures.insert(slot_id, texture);
                    }
                    Err(error) => observer.emit_error(
                        NictusCoreStatus::InvalidArgument,
                        format!("failed to open shared texture {slot_id}: {error}"),
                    ),
                }
            }
            SessionCommand::BindFence { handle } => {
                match open_shared_fence(self.media.graphics(), handle) {
                    Ok(fence) => self.fence = Some(fence),
                    Err(error) => observer.emit_error(
                        NictusCoreStatus::InvalidArgument,
                        format!("failed to open shared fence: {error}"),
                    ),
                }
            }
            SessionCommand::SubmitVideo {
                slot_id,
                wait_value,
                release_value,
                timestamp_ns,
            } => {
                self.submit_video(slot_id, wait_value, release_value, timestamp_ns, observer);
            }
            SessionCommand::SubmitAudio(frame) => {
                if !self.media.submit_audio(&frame) {
                    tracing::debug!(
                        target: "media",
                        timestamp_ms = frame.timestamp_ms,
                        "dropping audio while WebRTC is inactive"
                    );
                }
            }
        }
    }

    fn submit_video(
        &mut self,
        slot_id: u64,
        wait_value: u64,
        release_value: u64,
        timestamp_ns: u64,
        observer: &CoreObserver,
    ) {
        let Some(shared) = self.textures.get(&slot_id) else {
            observer.emit_error(
                NictusCoreStatus::InvalidArgument,
                format!("shared texture slot {slot_id} is not bound"),
            );

            return;
        };
        let Some(fence) = &self.fence else {
            observer.emit_error(
                NictusCoreStatus::InvalidState,
                "a shared fence must be bound before video submission",
            );

            return;
        };
        let fence = fence.fence.clone();
        let graphics = self.media.graphics().clone();
        let context = match graphics.context().cast::<ID3D11DeviceContext4>() {
            Ok(context) => context,
            Err(error) => {
                observer.emit_error(
                    NictusCoreStatus::Unsupported,
                    format!("D3D11.4 is required for shared fences: {error}"),
                );

                return;
            }
        };

        if let Err(error) = unsafe { context.Wait(&fence, wait_value) } {
            observer.emit_error(
                NictusCoreStatus::InternalError,
                format!("failed to wait for engine frame fence: {error}"),
            );
        }

        let source = shared.texture.clone();
        let frame = self.prepare_frame(&source, timestamp_ns);
        let prepared = match frame {
            Ok(frame) => frame,
            Err(error) => {
                observer.emit_error(NictusCoreStatus::InternalError, error);
                None
            }
        };

        if let Some(frame) = prepared
            && !self.media.submit_video(&frame)
        {
            tracing::debug!(target: "media", "dropping engine frame while WebRTC is inactive");
        }

        if let Err(error) = unsafe { context.Signal(&fence, release_value) } {
            observer.emit_error(
                NictusCoreStatus::InternalError,
                format!("failed to signal shared texture release: {error}"),
            );
        }

        unsafe {
            graphics.context().Flush();
        }
        observer.emit(EventPayload {
            slot_id,
            ..EventPayload::new(NictusCoreEventKind::TextureReleased, NictusCoreStatus::Ok)
        });
    }

    fn prepare_frame(
        &mut self,
        source: &ID3D11Texture2D,
        timestamp_ns: u64,
    ) -> Result<Option<crate::codec::VideoFrame>, String> {
        let Some(texture) = self
            .slots
            .prepare(source)
            .map_err(|error| format!("failed to convert shared engine texture: {error}"))?
        else {
            return Ok(None);
        };
        let timestamp_us = self.timestamps.absolute_us(timestamp_ns);
        let rtp_timestamp = ((u128::from(timestamp_us) * 90) / 1000) as u32;
        let output_width = texture.width();
        let output_height = texture.height();

        Ok(Some(crate::codec::VideoFrame::d3d11(
            crate::codec::VideoFrameType::Delta,
            texture,
            0,
            output_width,
            output_height,
            timestamp_us,
            rtp_timestamp,
        )))
    }
}

fn open_shared_texture(
    graphics: &Arc<Graphics>,
    raw: usize,
    format: u32,
    width: u32,
    height: u32,
) -> Result<SharedTexture, windows::core::Error> {
    let device = graphics.device().cast::<ID3D11Device1>()?;
    let texture =
        unsafe { device.OpenSharedResource1::<ID3D11Texture2D>(HANDLE(raw as *mut c_void)) }?;
    let mut description = Default::default();
    unsafe {
        texture.GetDesc(&mut description);
    }
    if description.Width != width
        || description.Height != height
        || description.Format.0 != format as i32
        || description.ArraySize != 1
        || description.MipLevels != 1
        || description.SampleDesc.Count != 1
    {
        return Err(windows::core::Error::new(
            windows::Win32::Foundation::E_INVALIDARG,
            "shared texture descriptor does not match the submitted metadata",
        ));
    }
    if description.Format != DXGI_FORMAT_B8G8R8A8_UNORM
        && description.Format != DXGI_FORMAT_R8G8B8A8_UNORM
    {
        return Err(windows::core::Error::new(
            windows::Win32::Foundation::E_INVALIDARG,
            "shared texture format must be BGRA8 or RGBA8",
        ));
    }

    Ok(SharedTexture { texture })
}

fn open_shared_fence(
    graphics: &Arc<Graphics>,
    raw: usize,
) -> Result<SharedFence, windows::core::Error> {
    let device = graphics.device().cast::<ID3D11Device5>()?;
    let mut fence = None;
    unsafe {
        device.OpenSharedFence(HANDLE(raw as *mut c_void), &mut fence)?;
    }
    let fence = fence.ok_or_else(|| {
        windows::core::Error::new(
            windows::Win32::Foundation::E_FAIL,
            "OpenSharedFence returned no fence",
        )
    })?;

    Ok(SharedFence { fence })
}

fn input_event(message: InputMessage) -> NictusCoreInputEvent {
    let mut event = NictusCoreInputEvent {
        timestamp_ms: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
            .unwrap_or_default(),
        ..NictusCoreInputEvent::default()
    };

    match message {
        InputMessage::Keyboard(message) => keyboard_event(&mut event, message),
        InputMessage::Mouse(message) => mouse_event(&mut event, message),
    }

    event
}

fn keyboard_event(event: &mut NictusCoreInputEvent, message: KeyboardEvent) {
    event.kind = NictusCoreInputKind::Keyboard as i32;
    event.keyboard_state = match message.state() {
        KeyState::Down => 1,
        KeyState::Up => 0,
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
}

fn mouse_event(event: &mut NictusCoreInputEvent, message: MouseEvent) {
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
            event.mouse_button = mouse_button(button);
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
}

fn mouse_button(button: MouseButton) -> i32 {
    match button {
        MouseButton::Left => 1,
        MouseButton::Right => 2,
        MouseButton::Middle => 3,
        MouseButton::X1 => 4,
        MouseButton::X2 => 5,
    }
}
