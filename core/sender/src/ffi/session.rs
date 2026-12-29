//! Raw-session command queue, worker, signaling, and shared-texture bridge.

use std::{
    collections::HashMap,
    ffi::c_void,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc as std_mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use parking_lot::Mutex;
use tokio::sync::{Mutex as AsyncMutex, mpsc, watch};
use windows::{
    Win32::{
        Foundation::{CloseHandle, GENERIC_ALL, HANDLE},
        Graphics::{
            Direct3D11::{
                D3D11_FENCE_FLAG_SHARED, ID3D11Device1, ID3D11Device5, ID3D11DeviceContext4,
                ID3D11Fence, ID3D11Texture2D,
            },
            Dxgi::Common::{
                DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM,
                DXGI_FORMAT_R10G10B10A2_UNORM,
            },
        },
    },
    core::{Interface, PCWSTR},
};

use crate::{
    ffi::{
        CoreObserver, EventPayload, RuntimeState, abi::NictusCoreEventKind,
        abi::NictusCoreObserver, abi::NictusCoreOptions, abi::NictusCoreRawSessionConfig,
        abi::NictusCoreSignal, abi::NictusCoreStatus, read_observer, read_options,
    },
    input::HostCursorState,
    media::{
        AudioFrame, TextureFormat, VideoFrame, VideoFramePayload, VideoFrameType,
        texture_pool::{DEFAULT_VIDEO_TEXTURE_POOL_CAPACITY, TexturePool},
    },
    session::{MediaSession, MediaSessionConfig, MediaSessionSignaling, Signal},
};

const AUDIO_SAMPLE_RATE: usize = 48_000;
const AUDIO_CHANNELS: usize = 2;
const AUDIO_FRAMES: usize = 480;

/// Opaque one-raw-session media handle.
pub struct NictusCoreRawSession {
    commands: mpsc::Sender<RawSessionCommand>,
    close: watch::Sender<bool>,
    worker: Mutex<Option<JoinHandle<()>>>,
    closing: AtomicBool,
}

enum RawSessionCommand {
    Signal(Signal),
    BindTexture {
        slot_id: u64,
        handle: usize,
        format: u32,
        width: u32,
        height: u32,
        array_index: u32,
        reply: std_mpsc::SyncSender<NictusCoreStatus>,
    },
    BindFence {
        handle: usize,
        reply: std_mpsc::SyncSender<NictusCoreStatus>,
    },
    SharedFence {
        reply: std_mpsc::SyncSender<u64>,
    },
    SubmitVideo {
        slot_id: u64,
        wait_value: u64,
        release_value: u64,
        timestamp_ns: u64,
    },
    SubmitAudio(AudioFrame),
    SetHostCursorVisible(bool),
}

struct RawSessionSignaling {
    observer: Arc<CoreObserver>,
    signals: AsyncMutex<mpsc::UnboundedReceiver<Signal>>,
}

#[async_trait::async_trait]
impl MediaSessionSignaling for RawSessionSignaling {
    fn on_signal(&self, signal: Signal) {
        self.observer.emit(
            EventPayload::new(NictusCoreEventKind::Signal, NictusCoreStatus::Ok)
                .with_signal(signal),
        );
    }

    async fn recv_signal(&self) -> Option<Signal> {
        self.signals.lock().await.recv().await
    }

    fn on_state_change(&self, state: crate::session::MediaSessionState) {
        self.observer.emit(
            EventPayload::new(NictusCoreEventKind::State, NictusCoreStatus::Ok).with_state(state),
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
    shared_handle: usize,
}

impl SharedFence {
    fn create(graphics: &Arc<crate::graphics::Graphics>) -> Result<Self, windows::core::Error> {
        let device = graphics.device().cast::<ID3D11Device5>()?;
        let mut fence: Option<ID3D11Fence> = None;
        unsafe {
            device.CreateFence(0, D3D11_FENCE_FLAG_SHARED, &mut fence)?;
        }

        let fence = fence.ok_or_else(|| {
            windows::core::Error::new(
                windows::Win32::Foundation::E_FAIL,
                "CreateFence returned no fence",
            )
        })?;

        let handle = unsafe { fence.CreateSharedHandle(None, GENERIC_ALL.0, PCWSTR::null())? };

        Ok(Self {
            fence,
            shared_handle: handle.0 as usize,
        })
    }
}

impl Drop for SharedFence {
    fn drop(&mut self) {
        if self.shared_handle != 0 {
            let _ = unsafe { CloseHandle(HANDLE(self.shared_handle as *mut c_void)) };
        }
    }
}

struct RawSessionVideoTimestamps {
    origin_us: Option<i64>,
    last_us: i64,
}

impl RawSessionVideoTimestamps {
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

/// Creates one asynchronous raw media session.
///
/// The session retains the shared runtime and borrows the strings and server
/// descriptors in `config` only for this call. `options` may be null for
/// defaults. `out_session` is cleared before validation and receives the new
/// handle on success.
///
/// The observer callback may run on the session worker thread until the
/// returned handle is destroyed.
///
/// # Safety
///
/// `runtime`, `config`, and `observer` must point to valid initialized values
/// of their declared types. If non-null, `options` must be readable.
/// `out_session` must point to a writable handle slot. The observer's context
/// and callback must remain valid until the session is destroyed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_raw_session_create(
    runtime: *const crate::ffi::NictusCoreRuntime,
    config: *const NictusCoreRawSessionConfig,
    options: *const NictusCoreOptions,
    observer: *const NictusCoreObserver,
    out_session: *mut *mut NictusCoreRawSession,
) -> NictusCoreStatus {
    if out_session.is_null() {
        return NictusCoreStatus::InvalidArgument;
    }

    unsafe {
        *out_session = std::ptr::null_mut();
    }

    let Some(runtime) = (unsafe { runtime.as_ref() }) else {
        return NictusCoreStatus::InvalidArgument;
    };

    let Some(config) = (unsafe { config.as_ref() }) else {
        return NictusCoreStatus::InvalidArgument;
    };

    let config = match MediaSessionConfig::try_from(*config) {
        Ok(config) => config,
        Err(status) => return status,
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
    let runtime = runtime.state.clone();

    let worker = match thread::Builder::new()
        .name("nictus-core-raw-session".to_owned())
        .spawn(move || {
            RawSessionWorker::run(runtime, config, worker_observer, command_rx, close_rx);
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

    let session = Box::new(NictusCoreRawSession {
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

fn enqueue_command(
    session: *const NictusCoreRawSession,
    command: RawSessionCommand,
) -> NictusCoreStatus {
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

/// Queues one typed WebRTC signal for a session.
///
/// The description and candidate pointers in `signal` are borrowed and copied
/// during this call. They do not need to remain valid after it returns.
///
/// # Safety
///
/// `signal` must point to a readable [`NictusCoreSignal`] whose non-null string
/// pointers refer to valid NUL-terminated UTF-8 data. `session` must satisfy the
/// handle requirements documented by [`nictus_core_raw_session_create`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_raw_session_receive_signal(
    session: *const NictusCoreRawSession,
    signal: *const NictusCoreSignal,
) -> NictusCoreStatus {
    let Some(signal) = (unsafe { signal.as_ref() }).copied() else {
        return NictusCoreStatus::InvalidArgument;
    };

    let signal = match Signal::try_from(signal) {
        Ok(signal) => signal,
        Err(status) => return status,
    };

    enqueue_command(session, RawSessionCommand::Signal(signal))
}

/// Opens one shared D3D11-compatible texture for a session.
///
/// `shared_handle` must be a shareable NT handle for a single-slice, single-mip,
/// single-sample BGRA8, RGBA8, or RGB10A2 texture whose descriptor matches
/// `format`, `width`, and `height`. `format` is the numeric DXGI format value.
///
/// The command blocks until the worker opens and validates the texture. The
/// function does not take ownership of the handle; the caller may close its
/// copy after this call returns. Only `array_index == 0` is currently
/// supported.
///
/// # Safety
///
/// `session` must be null or a live handle not being destroyed concurrently.
/// `shared_handle` must identify a valid D3D11 shared resource for the whole
/// call, as described above.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_raw_session_bind_texture(
    session: *const NictusCoreRawSession,
    slot_id: u64,
    shared_handle: u64,
    format: u32,
    width: u32,
    height: u32,
    array_index: u32,
) -> NictusCoreStatus {
    if shared_handle == 0 || width == 0 || height == 0 {
        return NictusCoreStatus::InvalidArgument;
    }

    let (reply, response) = std_mpsc::sync_channel(1);
    let status = enqueue_command(
        session,
        RawSessionCommand::BindTexture {
            slot_id,
            handle: shared_handle as usize,
            format,
            width,
            height,
            array_index,
            reply,
        },
    );

    if status != NictusCoreStatus::Ok {
        return status;
    }

    response.recv().unwrap_or(NictusCoreStatus::Closed)
}

/// Opens one shared fence for source-write and conversion-release signaling.
///
/// The fence is associated with the session's shared graphics device. Binding
/// another fence replaces the previous value. The function waits for the
/// worker to open the handle and does not take ownership of it.
///
/// # Safety
///
/// `session` must be null or a live handle not being destroyed concurrently.
/// `shared_handle` must be a non-zero, valid D3D11 shared fence handle for the
/// duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_raw_session_bind_fence(
    session: *const NictusCoreRawSession,
    shared_handle: u64,
) -> NictusCoreStatus {
    if shared_handle == 0 {
        return NictusCoreStatus::InvalidArgument;
    }

    let (reply, response) = std_mpsc::sync_channel(1);
    let status = enqueue_command(
        session,
        RawSessionCommand::BindFence {
            handle: shared_handle as usize,
            reply,
        },
    );

    if status != NictusCoreStatus::Ok {
        return status;
    }

    response.recv().unwrap_or(NictusCoreStatus::Closed)
}

/// Creates or returns the session's D3D11-owned shared fence handle.
///
/// The returned NT handle remains owned by the session and must not be closed
/// by the caller. It can be passed to `ID3D12Device::OpenSharedHandle` so the
/// engine can signal frame-ready values while Core signals release values from
/// its D3D11 context.
///
/// # Safety
///
/// `session` must be null or a live handle, and `out_handle` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_raw_session_shared_fence(
    session: *const NictusCoreRawSession,
    out_handle: *mut u64,
) -> NictusCoreStatus {
    if out_handle.is_null() {
        return NictusCoreStatus::InvalidArgument;
    }

    unsafe {
        *out_handle = 0;
    }

    let (reply, response) = std_mpsc::sync_channel(1);
    let status = enqueue_command(session, RawSessionCommand::SharedFence { reply });
    if status != NictusCoreStatus::Ok {
        return status;
    }

    match response.recv() {
        Ok(handle) if handle != 0 => {
            unsafe {
                *out_handle = handle;
            }

            NictusCoreStatus::Ok
        }
        Ok(_) => NictusCoreStatus::InvalidState,
        Err(_) => NictusCoreStatus::Closed,
    }
}

/// Queues one bound shared texture that the engine has finished writing.
///
/// `release_fence_value` must be greater than `wait_fence_value`. The worker
/// waits for the source GPU write, converts the texture for the sender
/// pipeline, and later emits a `TextureReleased` event with the same
/// `slot_id` after downstream GPU consumers release it.
/// `timestamp_ns` is on the engine's monotonic clock and is mapped onto the
/// session's absolute sender timeline.
///
/// # Safety
///
/// `session` must satisfy the handle requirements documented by
/// [`nictus_core_raw_session_create`]. `slot_id` must identify a texture that
/// was successfully bound with [`nictus_core_raw_session_bind_texture`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_raw_session_submit_video(
    session: *const NictusCoreRawSession,
    slot_id: u64,
    wait_fence_value: u64,
    release_fence_value: u64,
    timestamp_ns: u64,
) -> NictusCoreStatus {
    if release_fence_value <= wait_fence_value {
        return NictusCoreStatus::InvalidArgument;
    }

    enqueue_command(
        session,
        RawSessionCommand::SubmitVideo {
            slot_id,
            wait_value: wait_fence_value,
            release_value: release_fence_value,
            timestamp_ns,
        },
    )
}

/// Submits one 48 kHz stereo 10 ms interleaved float32 audio block.
///
/// `sample_count` must be exactly 960: 480 stereo frames. Samples are borrowed
/// only during this call, clamped to `[-1.0, 1.0]`, rounded, and converted to
/// signed 16-bit PCM. `timestamp_ms` is preserved on the producer's millisecond
/// clock.
///
/// # Safety
///
/// `session` must satisfy the handle requirements documented by
/// [`nictus_core_raw_session_create`]. `samples` must be non-null and point to
/// 960 readable `f32` values for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_raw_session_submit_audio_f32(
    session: *const NictusCoreRawSession,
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
        RawSessionCommand::SubmitAudio(AudioFrame {
            frames: AUDIO_FRAMES,
            channels: AUDIO_CHANNELS,
            sample_rate: AUDIO_SAMPLE_RATE as i32,
            timestamp_ms,
            samples,
        }),
    )
}

/// Publishes whether the engine currently renders a visible host cursor.
///
/// Any non-zero `visible` value requests that the cursor be shown in the
/// browser client; zero requests that it be hidden. The state is replayed when
/// a browser input channel becomes available.
///
/// # Safety
///
/// `session` must satisfy the handle requirements documented by
/// [`nictus_core_raw_session_create`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_raw_session_set_host_cursor_visible(
    session: *const NictusCoreRawSession,
    visible: u8,
) -> NictusCoreStatus {
    enqueue_command(
        session,
        RawSessionCommand::SetHostCursorVisible(visible != 0),
    )
}

fn request_close(session: &NictusCoreRawSession) {
    if !session.closing.swap(true, Ordering::AcqRel) {
        let _ = session.close.send(true);
    }
}

/// Requests asynchronous session closure.
///
/// A null handle is ignored. Repeated calls are safe. The handle remains owned
/// by the caller and must still be released with
/// [`nictus_core_raw_session_destroy`].
///
/// # Safety
///
/// `session` must be null or a live handle that is not being destroyed
/// concurrently.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_raw_session_close(session: *mut NictusCoreRawSession) {
    if let Some(session) = unsafe { session.as_ref() } {
        request_close(session);
    }
}

/// Closes and releases one session handle.
///
/// A null handle is ignored. This function requests closure, waits for the
/// session worker and its active observer callback to finish, and then frees
/// the handle. The caller must not use the handle after this call returns.
///
/// # Safety
///
/// `session` must be null or a live pointer returned by
/// [`nictus_core_raw_session_create`]. It must not be destroyed more than once
/// or accessed concurrently while this function runs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_raw_session_destroy(session: *mut NictusCoreRawSession) {
    if session.is_null() {
        return;
    }

    let session = unsafe { Box::from_raw(session) };
    request_close(&session);

    if let Some(worker) = session.worker.lock().take() {
        let _ = worker.join();
    }
}

struct RawSessionWorker;

impl RawSessionWorker {
    fn run(
        runtime: Arc<RuntimeState>,
        config: MediaSessionConfig,
        observer: Arc<CoreObserver>,
        mut commands: mpsc::Receiver<RawSessionCommand>,
        mut close: watch::Receiver<bool>,
    ) {
        let tokio_runtime = match tokio::runtime::Builder::new_current_thread()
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

        tokio_runtime.block_on(async move {
            let (signal_tx, signal_rx) = mpsc::unbounded_channel();
            let signaling = RawSessionSignaling {
                observer: observer.clone(),
                signals: AsyncMutex::new(signal_rx),
            };

            let media = match runtime.nictus.create_media_session(config, signaling).await {
                Ok(media) => media,
                Err(error) => {
                    observer.emit_error(
                        NictusCoreStatus::InternalError,
                        format!("failed to create raw media session: {error}"),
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
                input_observer.emit(
                    EventPayload::new(NictusCoreEventKind::Input, NictusCoreStatus::Ok)
                        .with_input(message.into()),
                );
            });

            let mut state = match RawSessionRuntime::new(media) {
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
            let mut cursor_heartbeat = tokio::time::interval_at(
                tokio::time::Instant::now() + Duration::from_secs(1),
                Duration::from_secs(1),
            );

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

                        state.execute(command, &observer, &signal_tx).await;
                    }
                    _ = cursor_heartbeat.tick() => {
                        state.publish_cursor_visibility();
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

struct RawSessionRuntime {
    media: MediaSession,
    texture_pool: TexturePool,
    textures: HashMap<u64, SharedTexture>,
    fence: Option<SharedFence>,
    timestamps: RawSessionVideoTimestamps,
    host_cursor_visible: Option<bool>,
}

impl RawSessionRuntime {
    fn new(media: MediaSession) -> Result<Self, crate::graphics::GraphicsError> {
        let resolution = media.config().video.resolution;
        let texture_pool = TexturePool::new(
            media.graphics().clone(),
            resolution.width,
            resolution.height,
            TextureFormat::NV12,
            DEFAULT_VIDEO_TEXTURE_POOL_CAPACITY,
        )?;

        Ok(Self {
            media,
            texture_pool,
            textures: HashMap::new(),
            fence: None,
            timestamps: RawSessionVideoTimestamps::new(),
            host_cursor_visible: None,
        })
    }

    async fn execute(
        &mut self,
        command: RawSessionCommand,
        observer: &CoreObserver,
        signals: &mpsc::UnboundedSender<Signal>,
    ) {
        match command {
            RawSessionCommand::Signal(signal) => {
                if signals.send(signal).is_err() {
                    observer.emit_error(
                        NictusCoreStatus::Closed,
                        "failed to queue remote signal: session signaling is closed",
                    );
                }
            }
            RawSessionCommand::BindTexture {
                slot_id,
                handle,
                format,
                width,
                height,
                array_index,
                reply,
            } => {
                if array_index != 0 {
                    observer.emit_error(
                        NictusCoreStatus::Unsupported,
                        "texture-array slots are not supported",
                    );

                    let _ = reply.send(NictusCoreStatus::Unsupported);

                    return;
                }

                match open_shared_texture(self.media.graphics(), handle, format, width, height) {
                    Ok(texture) => {
                        self.textures.insert(slot_id, texture);

                        let _ = reply.send(NictusCoreStatus::Ok);
                    }
                    Err(error) => {
                        observer.emit_error(
                            NictusCoreStatus::InvalidArgument,
                            format!("failed to open shared texture {slot_id}: {error}"),
                        );

                        let _ = reply.send(NictusCoreStatus::InvalidArgument);
                    }
                }
            }
            RawSessionCommand::BindFence { handle, reply } => {
                match open_shared_fence(self.media.graphics(), handle) {
                    Ok(fence) => {
                        self.fence = Some(fence);
                        let _ = reply.send(NictusCoreStatus::Ok);
                    }
                    Err(error) => {
                        observer.emit_error(
                            NictusCoreStatus::InvalidArgument,
                            format!("failed to open shared fence: {error}"),
                        );

                        let _ = reply.send(NictusCoreStatus::InvalidArgument);
                    }
                }
            }
            RawSessionCommand::SharedFence { reply } => {
                let handle = match self.fence.as_ref().filter(|fence| fence.shared_handle != 0) {
                    Some(fence) => fence.shared_handle as u64,
                    None => match SharedFence::create(self.media.graphics()) {
                        Ok(fence) => {
                            let handle = fence.shared_handle as u64;
                            self.fence = Some(fence);
                            handle
                        }
                        Err(error) => {
                            observer.emit_error(
                                NictusCoreStatus::InvalidState,
                                format!("failed to create shared fence: {error}"),
                            );
                            0
                        }
                    },
                };

                let _ = reply.send(handle);
            }
            RawSessionCommand::SubmitVideo {
                slot_id,
                wait_value,
                release_value,
                timestamp_ns,
            } => {
                self.submit_video(slot_id, wait_value, release_value, timestamp_ns, observer);
            }
            RawSessionCommand::SubmitAudio(frame) => {
                if !self.media.publish_audio(&frame) {
                    tracing::debug!(
                        target: "media",
                        timestamp_ms = frame.timestamp_ms,
                        "dropping audio while WebRTC is inactive"
                    );
                }
            }
            RawSessionCommand::SetHostCursorVisible(visible) => {
                self.host_cursor_visible = Some(visible);

                self.publish_cursor_visibility();
            }
        }
    }

    fn publish_cursor_visibility(&self) {
        let Some(visible) = self.host_cursor_visible else {
            return;
        };

        if !self
            .media
            .host_cursor_publisher()
            .publish_cursor_state(HostCursorState::new(visible))
        {
            tracing::debug!(
                target: "input",
                visible,
                "host cursor state was not published because no input channel is open"
            );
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
            && !self.media.publish_video(&frame)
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

        observer.emit(
            EventPayload::new(NictusCoreEventKind::TextureReleased, NictusCoreStatus::Ok)
                .with_slot_id(slot_id),
        );
    }

    fn prepare_frame(
        &mut self,
        source: &ID3D11Texture2D,
        timestamp_ns: u64,
    ) -> Result<Option<VideoFrame>, String> {
        let Some(texture) = self
            .texture_pool
            .prepare(source)
            .map_err(|error| format!("failed to convert shared engine texture: {error}"))?
        else {
            return Ok(None);
        };

        let timestamp_us = self.timestamps.absolute_us(timestamp_ns);
        let rtp_timestamp = ((u128::from(timestamp_us) * 90) / 1000) as u32;
        let output_width = texture.width();
        let output_height = texture.height();

        Ok(Some(VideoFrame {
            ty: VideoFrameType::Delta,
            width: output_width,
            height: output_height,
            timestamp_us,
            rtp_timestamp,
            payload: VideoFramePayload::D3D11Texture {
                texture,
                array_index: 0,
            },
        }))
    }
}

fn open_shared_texture(
    graphics: &Arc<crate::graphics::Graphics>,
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
        && description.Format != DXGI_FORMAT_R10G10B10A2_UNORM
    {
        return Err(windows::core::Error::new(
            windows::Win32::Foundation::E_INVALIDARG,
            "shared texture format must be BGRA8, RGBA8, or RGB10A2",
        ));
    }

    Ok(SharedTexture { texture })
}

fn open_shared_fence(
    graphics: &Arc<crate::graphics::Graphics>,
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

    Ok(SharedFence {
        fence,
        shared_handle: 0,
    })
}
