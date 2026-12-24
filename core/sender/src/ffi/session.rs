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
    codec::{AudioFrame, VideoFrame, VideoFrameType},
    ffi::{
        CoreObserver, EventPayload, RuntimeState, abi::NictusCoreEventKind,
        abi::NictusCoreObserver, abi::NictusCoreOptions, abi::NictusCoreRawSessionConfig,
        abi::NictusCoreSignal, abi::NictusCoreStatus, abi::RawSessionConfig, read_observer,
        read_options,
    },
    graphics::{
        TextureFormat,
        texture_slots::{DEFAULT_VIDEO_SLOT_COUNT, TextureSlots},
    },
    input::HostCursorState,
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
    Start,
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
}

impl MediaSessionSignaling for RawSessionSignaling {
    fn on_signal(&self, signal: Signal) {
        self.observer.emit(
            EventPayload::new(NictusCoreEventKind::Signal, NictusCoreStatus::Ok)
                .with_signal(signal),
        );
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

    let config = match RawSessionConfig::try_from(*config) {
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

/// Starts WebRTC offer generation for a session.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_raw_session_start(
    session: *const NictusCoreRawSession,
) -> NictusCoreStatus {
    enqueue_command(session, RawSessionCommand::Start)
}

/// Queues one typed WebRTC signal for a session.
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

/// Submits one shared texture that the engine has finished writing.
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
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_raw_session_close(session: *mut NictusCoreRawSession) {
    if let Some(session) = unsafe { session.as_ref() } {
        request_close(session);
    }
}

/// Closes and releases one session handle.
///
/// This function waits for the session worker and all active callbacks to stop.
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
        config: RawSessionConfig,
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
            let mut media_config = MediaSessionConfig::new();
            media_config.audio_enabled = config.audio_enabled;
            let signaling = RawSessionSignaling {
                observer: observer.clone(),
            };

            let media = match runtime
                .nictus
                .create_media_session(media_config, config.session.clone(), signaling)
                .await
            {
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

                        state.execute(command, &observer).await;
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
    slots: TextureSlots,
    textures: HashMap<u64, SharedTexture>,
    fence: Option<SharedFence>,
    timestamps: RawSessionVideoTimestamps,
    host_cursor_visible: Option<bool>,
}

impl RawSessionRuntime {
    fn new(media: MediaSession) -> Result<Self, crate::graphics::GraphicsError> {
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
            timestamps: RawSessionVideoTimestamps::new(),
            host_cursor_visible: None,
        })
    }

    async fn execute(&mut self, command: RawSessionCommand, observer: &CoreObserver) {
        match command {
            RawSessionCommand::Start => {
                if let Err(error) = self.media.start().await {
                    observer.emit_error(
                        NictusCoreStatus::InternalError,
                        format!("failed to start raw media session: {error}"),
                    );
                }
            }
            RawSessionCommand::Signal(signal) => {
                if let Err(error) = self.media.on_signal(signal).await {
                    observer.emit_error(
                        NictusCoreStatus::InternalError,
                        format!("failed to apply signal: {error}"),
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
            RawSessionCommand::SubmitVideo {
                slot_id,
                wait_value,
                release_value,
                timestamp_ns,
            } => {
                self.submit_video(slot_id, wait_value, release_value, timestamp_ns, observer);
            }
            RawSessionCommand::SubmitAudio(frame) => {
                if !self.media.submit_audio(&frame) {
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
            .input()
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

        Ok(Some(VideoFrame::d3d11(
            VideoFrameType::Delta,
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
    {
        return Err(windows::core::Error::new(
            windows::Win32::Foundation::E_INVALIDARG,
            "shared texture format must be BGRA8 or RGBA8",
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

    Ok(SharedFence { fence })
}
