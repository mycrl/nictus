//! Desktop capture and input integration for one Nictus media session.
//!
//! This module is the desktop host adapter. It owns Windows Graphics Capture,
//! system-audio loopback, and browser input injection while delegating WebRTC
//! and media-track lifetime to [`MediaSession`].

use std::{
    io::Error as IoError,
    result::Result as StdResult,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, SyncSender, TrySendError, channel, sync_channel},
    },
    thread::{Builder, JoinHandle},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use parking_lot::Mutex;

use crate::{
    adapter::VideoCodecCatalog,
    capture::{
        CaptureError,
        audio::{
            AudioCapture, AudioCaptureError, AudioCaptureOptions, AudioFrame as CapturedAudioFrame,
            AudioSink,
        },
        video::{
            MonitorInfo, VideoCapture, VideoCaptureOptions, VideoCapturedFrame, VideoFrameSink,
        },
    },
    codec::{
        AudioFrame, VideoCodec as EncoderImplementation, VideoCodecId, VideoFrame, VideoFrameType,
    },
    hal::{
        Graphics, GraphicsError, TextureFormat,
        texture_slots::{DEFAULT_VIDEO_SLOT_COUNT, TextureSlots},
    },
    input::{Input, InputBounds, InputError, InputMessage},
    session::{
        MediaSession, MediaSessionConfig, MediaSessionError, MediaSessionMedia,
        MediaSessionSignaling, SessionInfo, Signal, VideoSettings,
    },
};

const INPUT_QUEUE: usize = 256;

/// Failure from desktop capture, input, or the underlying media session.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DesktopMediaSessionError {
    /// The media session failed.
    #[error(transparent)]
    Session(#[from] MediaSessionError),

    /// The shared D3D11 graphics device could not create capture resources.
    #[error("graphics failed: {0}")]
    Graphics(#[from] GraphicsError),

    /// The selected display could not be used for capture.
    #[error("capture failed: {0}")]
    Capture(#[from] CaptureError),

    /// System-audio capture could not be created or started.
    #[error("system-audio capture failed: {0}")]
    AudioCapture(#[from] AudioCaptureError),

    /// The input worker thread could not be started.
    #[error("input worker failed: {0}")]
    InputWorker(IoError),

    /// The configured input backend could not be initialized or used.
    #[error("input backend failed: {0}")]
    Input(#[from] InputError),

    /// The capture controller thread could not be started.
    #[error("capture worker failed: {0}")]
    CaptureWorker(IoError),

    /// Capture-backed video requires a hardware encoder for D3D11 textures.
    #[error("capture-backed video requires a hardware encoder")]
    HardwareEncoderRequired,
}

/// Result type used by the desktop media-session adapter.
pub type Result<T> = StdResult<T, DesktopMediaSessionError>;

/// Desktop capture and input configuration for one media session.
#[derive(Debug)]
pub struct DesktopMediaSessionConfig {
    /// Display selected for capture.
    pub monitor: MonitorInfo,
    /// Optional system-audio loopback configuration.
    pub audio: Option<AudioCaptureOptions>,
    /// Whether Windows Graphics Capture includes the cursor.
    pub cursor: bool,
    /// Whether Windows Graphics Capture draws its border.
    pub draw_border: bool,
    /// Whether to accept browser input on the `input` data channel.
    pub input_enabled: bool,
}

impl DesktopMediaSessionConfig {
    /// Creates a desktop configuration with default capture and input options.
    ///
    /// ```no_run
    /// use nictus_core::{capture::video::MonitorInfo, desktop::DesktopMediaSessionConfig};
    ///
    /// fn configure(monitor: MonitorInfo) -> DesktopMediaSessionConfig {
    ///     let mut config = DesktopMediaSessionConfig::new(monitor);
    ///     config.cursor = true;
    ///     config.draw_border = false;
    ///     config.input_enabled = true;
    ///     config
    /// }
    /// ```
    pub fn new(monitor: MonitorInfo) -> Self {
        Self {
            monitor,
            audio: None,
            cursor: true,
            draw_border: false,
            input_enabled: false,
        }
    }
}

/// One desktop capture-backed media session.
///
/// Fields are ordered so input stops first, capture releases its devices before
/// the peer connection, and the core media session is dropped last.
pub struct DesktopMediaSession {
    input: Option<Arc<Mutex<DesktopInputChannels>>>,
    _capture: DesktopCaptureController,
    media: MediaSession,
}

impl DesktopMediaSession {
    /// Returns the core session information associated with this stream.
    ///
    /// ```no_run
    /// use nictus_core::desktop::DesktopMediaSession;
    ///
    /// fn describe(session: &DesktopMediaSession) {
    ///     println!("{}", session.session().id);
    /// }
    /// ```
    pub fn session(&self) -> &SessionInfo {
        self.media.session()
    }

    /// Returns the cloneable media-track handle used by capture sources.
    ///
    /// ```no_run
    /// use nictus_core::desktop::DesktopMediaSession;
    ///
    /// fn inspect(session: &DesktopMediaSession) {
    ///     let media = session.media();
    ///     println!("active: {}", media.is_active());
    /// }
    /// ```
    pub fn media(&self) -> MediaSessionMedia {
        self.media.media()
    }

    /// Starts negotiation when this SDK instance is the offerer.
    ///
    /// ```no_run
    /// use nictus_core::desktop::{DesktopMediaSession, DesktopMediaSessionError};
    ///
    /// async fn negotiate(
    ///     session: &mut DesktopMediaSession,
    /// ) -> Result<(), DesktopMediaSessionError> {
    ///     session.start().await?;
    ///     Ok(())
    /// }
    /// ```
    pub async fn start(&mut self) -> Result<()> {
        self.media.start().await.map_err(Into::into)
    }

    /// Handles one signaling message received from the application.
    ///
    /// ```no_run
    /// use nictus_core::{
    ///     desktop::{DesktopMediaSession, DesktopMediaSessionError},
    ///     session::{IceCandidate, Signal},
    /// };
    ///
    /// async fn apply(
    ///     session: &mut DesktopMediaSession,
    /// ) -> Result<(), DesktopMediaSessionError> {
    ///     session
    ///         .on_signal(Signal::IceCandidate(IceCandidate {
    ///             candidate: "candidate:1 1 udp 1 127.0.0.1 5000 typ host".to_owned(),
    ///             sdp_mid: "0".to_owned(),
    ///             sdp_mline_index: 0,
    ///         }))
    ///         .await?;
    ///     Ok(())
    /// }
    /// ```
    pub async fn on_signal(&mut self, signal: Signal) -> Result<()> {
        self.media.on_signal(signal).await.map_err(Into::into)
    }

    pub(crate) fn attach(
        media: MediaSession,
        desktop: DesktopMediaSessionConfig,
        graphics: Arc<Graphics>,
    ) -> Result<Self> {
        let session_id = media.session().id.clone();
        let monitor_name = desktop.monitor.name.clone();
        let monitor_device_name = desktop.monitor.device_name.clone();
        let monitor_index = desktop.monitor.index;
        let source_width = desktop.monitor.width;
        let source_height = desktop.monitor.height;
        let output_width = media.session().settings.resolution.width;
        let output_height = media.session().settings.resolution.height;
        let output_fps = media.session().settings.fps;
        let audio_enabled = desktop.audio.is_some();
        let input_enabled = desktop.input_enabled;
        let input = desktop
            .input_enabled
            .then(|| DesktopInputChannels::new(&desktop.monitor))
            .transpose()?
            .map(|input| Arc::new(Mutex::new(input)));

        if let Some(input) = &input {
            let input = input.lock().dispatcher();

            media.set_input_handler(move |message| input.send(message));
        }

        let capture = DesktopCaptureController::new(DesktopCaptureStartup {
            graphics,
            video: media.session().settings.clone(),
            config: desktop,
            media: media.media(),
            signaling: media.signaling(),
        })?;

        tracing::info!(
            target: "nictus",
            session_id = %session_id,
            monitor = %monitor_name,
            device_name = %monitor_device_name,
            monitor_index,
            source_width,
            source_height,
            output_width,
            output_height,
            output_fps,
            audio_enabled,
            input_enabled,
            "desktop capture attached to media session"
        );

        Ok(Self {
            input,
            _capture: capture,
            media,
        })
    }
}

impl Drop for DesktopMediaSession {
    fn drop(&mut self) {
        tracing::info!(
            target: "nictus",
            session_id = %self.media.session().id,
            input = self.input.is_some(),
            "dropping desktop media session; stopping input before capture and WebRTC teardown"
        );

        if let Some(input) = &self.input {
            input.lock().stop();
        }
    }
}

struct DesktopCaptureStartup {
    config: DesktopMediaSessionConfig,
    graphics: Arc<Graphics>,
    video: VideoSettings,
    media: MediaSessionMedia,
    signaling: Arc<dyn MediaSessionSignaling>,
}

struct DesktopCaptureController {
    stop: Sender<()>,
    worker: Option<JoinHandle<()>>,
}

impl DesktopCaptureController {
    fn new(startup: DesktopCaptureStartup) -> Result<Self> {
        let (stop, receiver) = channel();
        let (startup_tx, startup_rx) = channel();
        let worker = Builder::new()
            .name("nictus-capture".to_owned())
            .spawn(move || Self::run(receiver, startup, startup_tx))
            .map_err(DesktopMediaSessionError::CaptureWorker)?;

        match startup_rx.recv() {
            Ok(Ok(())) => {}
            Ok(Err(message)) => {
                let _ = worker.join();

                return Err(DesktopMediaSessionError::CaptureWorker(IoError::other(
                    message,
                )));
            }
            Err(_) => {
                let _ = worker.join();

                return Err(DesktopMediaSessionError::CaptureWorker(IoError::other(
                    "capture worker exited before publishing startup",
                )));
            }
        }

        Ok(Self {
            stop,
            worker: Some(worker),
        })
    }

    fn run(
        receiver: Receiver<()>,
        startup: DesktopCaptureStartup,
        startup_tx: Sender<StdResult<(), String>>,
    ) {
        let audio_capture =
            match start_audio_capture(startup.config.audio.as_ref(), startup.media.clone()) {
                Ok(capture) => capture,
                Err(error) => {
                    let _ = startup_tx.send(Err(error.to_string()));
                    startup.signaling.on_error(&error.to_string());

                    return;
                }
            };

        let screen_capture = match start_screen_capture(
            startup.config.monitor.clone(),
            startup.graphics,
            &startup.config,
            &startup.video,
            startup.media.clone(),
            &startup.signaling,
        ) {
            Ok(capture) => capture,
            Err(error) => {
                let _ = startup_tx.send(Err(error.to_string()));
                startup.signaling.on_error(&error.to_string());

                return;
            }
        };

        let _captures = (audio_capture, screen_capture);

        tracing::info!(
            target: "capture",
            config = ?startup.config,
            video = ?startup.video,
            audio = startup.config.audio.is_some(),
            "capture session running; frames are gated until WebRTC connects"
        );

        let _ = startup_tx.send(Ok(()));
        let _ = receiver.recv();
    }
}

impl Drop for DesktopCaptureController {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }

        tracing::info!(
            target: "capture",
            "capture session worker stopped; audio and screen capture resources released"
        );
    }
}

struct DesktopInputChannels {
    sender: SyncSender<InputMessage>,
    stop: Arc<AtomicBool>,
}

impl DesktopInputChannels {
    fn new(monitor: &MonitorInfo) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = sync_channel::<InputMessage>(INPUT_QUEUE);
        let worker_stop = stop.clone();
        let bounds = InputBounds::new(monitor.left, monitor.top, monitor.width, monitor.height);
        let mut input = Input::new(bounds)?;

        Builder::new()
            .name("nictus-input".to_owned())
            .spawn(move || {
                while !worker_stop.load(Ordering::Acquire) {
                    let Ok(message) = receiver.recv_timeout(Duration::from_millis(100)) else {
                        continue;
                    };

                    if let Err(error) = input.send(&message) {
                        tracing::warn!(%error, "failed to inject browser input");
                    }
                }
            })
            .map_err(DesktopMediaSessionError::InputWorker)?;

        Ok(Self { sender, stop })
    }

    fn dispatcher(&self) -> DesktopInputDispatcher {
        DesktopInputDispatcher {
            sender: self.sender.clone(),
            stop: self.stop.clone(),
        }
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Drop for DesktopInputChannels {
    fn drop(&mut self) {
        self.stop();
    }
}

struct DesktopInputDispatcher {
    sender: SyncSender<InputMessage>,
    stop: Arc<AtomicBool>,
}

impl DesktopInputDispatcher {
    fn send(&self, message: InputMessage) {
        match self.sender.try_send(message) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                tracing::warn!(target: "input", "dropping remote input because the queue is full");
            }
            Err(TrySendError::Disconnected(_)) => {
                self.stop.store(true, Ordering::Release);
            }
        }
    }
}

struct DesktopAudioSink {
    media: MediaSessionMedia,
}

impl AudioSink for DesktopAudioSink {
    fn on_audio(&self, frame: &CapturedAudioFrame<'_>) {
        self.media.submit_audio(&AudioFrame {
            frames: frame.frames() as usize,
            channels: usize::from(frame.channels()),
            sample_rate: frame.sample_rate() as i32,
            timestamp_ms: frame.timestamp().as_millis() as i64,
            samples: frame.samples().to_vec(),
        });
    }
}

#[derive(Default)]
struct DesktopVideoTimestamps {
    // The first delivered frame anchors the Windows Graphics Capture clock to
    // the Unix clock used by WebRTC.
    origin_us: Option<i64>,
    // WGC may occasionally repeat a presentation timestamp. WebRTC rejects
    // non-monotonic frames, so the last value is advanced by at least 1 us.
    last_us: i64,
}

struct DesktopVideoSink {
    media: MediaSessionMedia,
    timestamps: Mutex<DesktopVideoTimestamps>,
    failed: AtomicBool,
    signaling: Arc<dyn MediaSessionSignaling>,
}

impl DesktopVideoSink {
    fn fail(&self, message: &str) {
        if !self.failed.swap(true, Ordering::AcqRel) {
            tracing::error!("{message}");

            self.signaling.on_error(message);
        }
    }
}

impl VideoFrameSink for DesktopVideoSink {
    fn on_frame(&self, frame: &VideoCapturedFrame) {
        if !self.media.is_active() {
            return;
        }

        let texture = frame.texture().clone();
        let now_us = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_micros() as i64)
            .unwrap_or_default();

        let timestamp_us = {
            let mut timestamps = self.timestamps.lock();

            timestamps.last_us = ((*timestamps
                .origin_us
                .get_or_insert(now_us - frame.timestamp().as_micros() as i64))
                + frame.timestamp().as_micros() as i64)
                .max(timestamps.last_us.saturating_add(1));

            timestamps.last_us
        };

        let rtp_timestamp = ((timestamp_us.max(0) as u128 * 90) / 1000) as u32;
        let video = VideoFrame::d3d11(
            VideoFrameType::Delta,
            texture,
            0,
            frame.width(),
            frame.height(),
            timestamp_us.max(0) as u64,
            rtp_timestamp,
        );

        if !self.media.submit_video(&video) {
            self.fail("WebRTC rejected the D3D11 video frame");
        }
    }
}

fn start_audio_capture(
    config: Option<&AudioCaptureOptions>,
    media: MediaSessionMedia,
) -> Result<Option<AudioCapture>> {
    let Some(config) = config else {
        return Ok(None);
    };

    let mut capture = AudioCapture::new_with_options(
        config.clone(),
        DesktopAudioSink {
            media: media.clone(),
        },
    )?;

    capture.start()?;

    Ok(Some(capture))
}

fn start_screen_capture(
    monitor: MonitorInfo,
    graphics: Arc<Graphics>,
    config: &DesktopMediaSessionConfig,
    video: &VideoSettings,
    media: MediaSessionMedia,
    signaling: &Arc<dyn MediaSessionSignaling>,
) -> Result<VideoCapture> {
    let slots = Arc::new(TextureSlots::new(
        graphics,
        video.resolution.width,
        video.resolution.height,
        TextureFormat::NV12,
        DEFAULT_VIDEO_SLOT_COUNT,
    )?);

    let mut capture = VideoCapture::new_with_options(
        monitor.id,
        slots,
        DesktopVideoSink {
            media,
            timestamps: Mutex::new(DesktopVideoTimestamps::default()),
            failed: AtomicBool::new(false),
            signaling: signaling.clone(),
        },
        VideoCaptureOptions {
            output_fps: f64::from(video.fps),
            cursor: config.cursor,
            draw_border: config.draw_border,
        },
    )?;

    capture.start()?;

    Ok(capture)
}

pub(crate) fn select_hardware_encoder(
    config: &mut MediaSessionConfig,
    codec: VideoCodecId,
    graphics: &Arc<Graphics>,
) -> Result<()> {
    if config
        .encoder_implementation
        .is_some_and(|implementation| matches!(implementation, EncoderImplementation::Fallback(_)))
    {
        return Err(DesktopMediaSessionError::HardwareEncoderRequired);
    }

    if config.encoder_implementation.is_none() {
        config.encoder_implementation = VideoCodecCatalog::encoder_implementations(codec, graphics)
            .into_iter()
            .find(|implementation| !matches!(implementation, EncoderImplementation::Fallback(_)));
    }

    if config.encoder_implementation.is_none() {
        return Err(DesktopMediaSessionError::HardwareEncoderRequired);
    }

    Ok(())
}
