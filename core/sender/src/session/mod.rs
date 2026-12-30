//! One source-agnostic Nictus media session.
//!
//! The session owns WebRTC tracks and the signaling state machine.
//! Applications provide a [`MediaSessionSignaling`] implementation that both
//! delivers local signals and yields remote signals, and submit frames through
//! [`MediaPublisher`]. Monitor and window capture is provided by
//! [`crate::session::capture`].

pub mod capture;
pub mod encoder;

use std::{
    result::Result as StdResult,
    str::FromStr,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

use async_trait::async_trait;
use parking_lot::Mutex;

use crate::{
    codec::{VideoCodec as EncoderImplementation, VideoCodecId},
    cxx::{DataState, PeerConnectionState},
    graphics::{Graphics, GraphicsError},
    input::{HostCursorState, HostCursorStateMessage, InputMessage},
    media::{AudioFrame, VideoFrame},
    rtc::{
        channel::{RTCDataChannel, Sink, SinkListener},
        codec::{IVideoEncoderFactory, RTCVideoCodecFactories},
        connection::{
            RTCBitrateSettings, RTCConfigurationBuilder, RTCError, RTCFieldTrial, RTCFieldTrials,
            RTCIceServer, RTCPeerConnection,
        },
        description::{
            AddIceCandidateError, CreateDescriptionError, RTCIceCandidate, RTCSessionDescription,
            RTCSessionDescriptionType, SetDescriptionError,
        },
        observer::RTCPeerConnectionObserver,
        track::{
            AudioTrack, MediaStreamError as TrackError, MediaStreamTrack, VideoSenderParameters,
            VideoTrack,
        },
    },
    session::encoder::{NictusVideoEncoderFactory, VideoCodecCatalog},
};

/// One STUN or TURN server used during ICE.
pub type IceServer = RTCIceServer;

/// One supported output resolution.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct VideoResolution {
    /// Output width in pixels.
    pub width: u32,
    /// Output height in pixels.
    pub height: u32,
}

impl FromStr for VideoResolution {
    type Err = String;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        let (width, height) = value
            .split_once('x')
            .ok_or_else(|| format!("Invalid resolution '{value}', expected WIDTHxHEIGHT"))?;

        let width = width
            .parse::<u32>()
            .map_err(|_| format!("Invalid width in resolution '{value}'"))?;

        let height = height
            .parse::<u32>()
            .map_err(|_| format!("Invalid height in resolution '{value}'"))?;

        if width == 0 || height == 0 {
            return Err(format!(
                "Resolution dimensions must be greater than zero: '{value}'"
            ));
        }

        Ok(Self { width, height })
    }
}

/// Selected video stream configuration for one session.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct VideoStreamConfig {
    /// Codec used to encode the session.
    pub codec: VideoCodecId,
    /// Output resolution.
    pub resolution: VideoResolution,
    /// Maximum output frame rate.
    pub fps: u32,
    /// Minimum video bitrate in kilobits per second.
    pub min_bitrate_kbps: u32,
    /// Initial target bitrate in kilobits per second.
    ///
    /// This value is used as WebRTC's initial estimate and encoder bitrate
    /// before congestion control adjusts the rate within the configured range.
    pub bitrate_kbps: u32,
    /// Maximum video bitrate in kilobits per second.
    pub max_bitrate_kbps: u32,
}

impl VideoStreamConfig {
    fn bitrate_range_bps(&self) -> Option<(u32, u32, u32)> {
        let min = self.min_bitrate_kbps.checked_mul(1_000)?;
        let start = self.bitrate_kbps.checked_mul(1_000)?;
        let max = self.max_bitrate_kbps.checked_mul(1_000)?;

        (min > 0 && min <= start && start <= max && max <= i32::MAX as u32)
            .then_some((min, start, max))
    }
}

/// Which part of an offer/answer exchange a description represents.
pub type SessionDescriptionType = RTCSessionDescriptionType;

/// One SDP offer, answer, provisional answer, or rollback.
pub type SessionDescription = RTCSessionDescription;

/// One ICE candidate.
pub type IceCandidate = RTCIceCandidate;

/// Signaling message emitted or accepted by a core media session.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub enum Signal {
    /// Remote or local offer.
    Offer(SessionDescription),
    /// Remote or local answer.
    Answer(SessionDescription),
    /// Remote or local ICE candidate.
    IceCandidate(IceCandidate),
}

/// Failure from media setup, WebRTC signaling, or SDK lifecycle operations.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum MediaSessionError {
    /// The shared D3D11 graphics device could not be created or used.
    #[error("graphics failed: {0}")]
    Graphics(#[from] GraphicsError),

    /// WebRTC could not create or configure the peer connection.
    #[error("peer connection failed: {0}")]
    Rtc(#[from] RTCError),

    /// A video or audio track could not be created.
    #[error("media track failed: {0}")]
    Track(#[from] TrackError),

    /// WebRTC could not create an offer or answer.
    #[error("description creation failed: {0}")]
    CreateDescription(#[from] CreateDescriptionError),

    /// WebRTC could not apply a local or remote description.
    #[error("description application failed: {0}")]
    SetDescription(#[from] SetDescriptionError),

    /// WebRTC rejected a remote ICE candidate.
    #[error("ICE candidate failed: {0}")]
    IceCandidate(#[from] AddIceCandidateError),

    /// The output resolution contains a zero dimension.
    #[error("video resolution must be greater than zero")]
    InvalidResolution,

    /// Video encoding requires even dimensions.
    #[error("video resolution must use even dimensions")]
    OddResolution,

    /// The output frame rate is zero.
    #[error("video FPS must be greater than zero")]
    InvalidFps,

    /// The video bitrate range is empty or exceeds WebRTC's bitrate limit.
    #[error(
        "video bitrates must be non-zero, satisfy min <= bitrate <= max, and fit WebRTC's bitrate range"
    )]
    InvalidBitrate,

    /// The selected encoder implementation does not match the session codec.
    #[error("encoder implementation does not match the session codec")]
    InvalidEncoderImplementation,

    /// No encoder is available for the selected codec.
    #[error("no video encoder is available for the selected codec")]
    EncoderUnavailable,

    /// A remote description has already been applied.
    #[error("a remote description is already active")]
    RemoteDescriptionAlreadySet,

    /// The remote SDP is empty.
    #[error("received an empty SDP")]
    EmptySdp,

    /// The SDK has not been initialized by the embedding application.
    #[error("Nictus Core is not initialized; call nictus_core::initialize() first")]
    NotInitialized,
}

/// Result type used by the SDK.
pub type Result<T> = StdResult<T, MediaSessionError>;

/// Full configuration for one media session.
#[derive(Debug)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct MediaSessionConfig {
    /// Opaque application session identifier.
    pub id: String,
    /// Selected video stream configuration.
    pub video: VideoStreamConfig,
    /// Whether this peer creates and sends the initial WebRTC offer.
    ///
    /// When `false`, the session waits for a remote offer and answers it.
    pub active_offer: bool,
    /// Whether to create and advertise an outgoing audio track.
    pub audio_enabled: bool,
    /// ICE servers supplied by the application.
    pub ice_servers: Vec<IceServer>,
    /// Pacer burst interval in milliseconds.
    ///
    /// `None` or `Some(0)` keeps WebRTC's default.
    pub pacer_burst_interval_ms: Option<u32>,
    /// WebRTC field trials applied when creating the peer connection.
    ///
    /// The SDK default prioritizes frame dropping over queue growth and enables
    /// faster bandwidth probing after congestion clears.
    pub field_trials: Option<RTCFieldTrials>,
    /// Exact encoder implementation, or automatic selection when `None`.
    pub encoder_implementation: Option<EncoderImplementation>,
}

impl MediaSessionConfig {
    /// Creates a session configuration with the required identity and video
    /// settings, plus default WebRTC and encoder options.
    ///
    /// ```no_run
    /// use nictus_core::{
    ///     codec::VideoCodecId,
    ///     session::{MediaSessionConfig, VideoResolution, VideoStreamConfig},
    /// };
    ///
    /// let mut config = MediaSessionConfig::new(
    ///     "session",
    ///     VideoStreamConfig {
    ///         codec: VideoCodecId::AVC,
    ///         resolution: VideoResolution {
    ///             width: 1920,
    ///             height: 1080,
    ///         },
    ///         fps: 60,
    ///         min_bitrate_kbps: 1_000,
    ///         bitrate_kbps: 8_000,
    ///         max_bitrate_kbps: 12_000,
    ///     },
    /// );
    /// config.audio_enabled = true;
    /// ```
    pub fn new(id: impl Into<String>, video: VideoStreamConfig) -> Self {
        Self {
            id: id.into(),
            video,
            active_offer: false,
            audio_enabled: false,
            ice_servers: Vec::new(),
            pacer_burst_interval_ms: None,
            field_trials: Some(Self::default_field_trials()),
            encoder_implementation: None,
        }
    }

    fn default_field_trials() -> RTCFieldTrials {
        RTCFieldTrials {
            congestion_window_queue_size_ms: Some(250),
            congestion_window_min_bitrate_bps: Some(30_000),
            congestion_window_drop_frame: Some(true),
            alr_probing: Some(true),
            bwe_rapid_recovery_experiment: Some(true),
            custom: vec![RTCFieldTrial {
                name: "WebRTC-AddPacingToCongestionWindowPushback".to_owned(),
                value: "Enabled".to_owned(),
            }],
            ..RTCFieldTrials::default()
        }
    }

    pub(crate) fn validate(&self) -> Result<()> {
        if self.video.resolution.width == 0 || self.video.resolution.height == 0 {
            return Err(MediaSessionError::InvalidResolution);
        }

        if !self.video.resolution.width.is_multiple_of(2)
            || !self.video.resolution.height.is_multiple_of(2)
        {
            return Err(MediaSessionError::OddResolution);
        }

        if self.video.fps == 0 {
            return Err(MediaSessionError::InvalidFps);
        }

        if self.video.bitrate_range_bps().is_none() {
            return Err(MediaSessionError::InvalidBitrate);
        }

        if self
            .encoder_implementation
            .is_some_and(|implementation| implementation.codec_id() != self.video.codec)
        {
            return Err(MediaSessionError::InvalidEncoderImplementation);
        }

        Ok(())
    }

    fn select_encoder(&mut self, graphics: &Arc<Graphics>) -> Result<()> {
        if self.encoder_implementation.is_none() {
            let implementations =
                VideoCodecCatalog::encoder_implementations(self.video.codec, graphics);
            self.encoder_implementation = implementations
                .iter()
                .copied()
                .find(|implementation| !matches!(implementation, EncoderImplementation::Fallback))
                .or_else(|| implementations.into_iter().next());
        }

        if self.encoder_implementation.is_none() {
            return Err(MediaSessionError::EncoderUnavailable);
        }

        tracing::info!(
            target: "codec.lifecycle",
            codec = ?self.video.codec,
            encoder = ?self.encoder_implementation,
            "video encoder selected"
        );

        Ok(())
    }
}

/// SDK lifecycle state independent of WebRTC-specific types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub enum MediaSessionState {
    /// The peer connection has been created.
    New,
    /// ICE or DTLS negotiation is in progress.
    Connecting,
    /// Media and data can flow.
    Connected,
    /// Connectivity was temporarily lost.
    Disconnected,
    /// The connection failed and cannot recover by itself.
    Failed,
    /// The peer connection closed.
    Closed,
}

impl From<PeerConnectionState> for MediaSessionState {
    fn from(state: PeerConnectionState) -> Self {
        match state {
            PeerConnectionState::PeerConnectionStateNew => Self::New,
            PeerConnectionState::PeerConnectionStateConnecting => Self::Connecting,
            PeerConnectionState::PeerConnectionStateConnected => Self::Connected,
            PeerConnectionState::PeerConnectionStateDisconnected => Self::Disconnected,
            PeerConnectionState::PeerConnectionStateFailed => Self::Failed,
            PeerConnectionState::PeerConnectionStateClose => Self::Closed,
        }
    }
}

/// Callbacks emitted by the SDK.
///
/// Implementations must be thread-safe because signaling, state, and error
/// notifications can originate from asynchronous SDK work. Callbacks should
/// hand off work to the application runtime instead of blocking.
#[async_trait]
pub trait MediaSessionSignaling: Send + Sync + 'static {
    /// Receives a signaling message generated by the SDK.
    ///
    /// Deliver this message through the application's signaling transport. When
    /// the session creates an offer or answers a remote offer, the callback
    /// receives the corresponding description. Local ICE candidates produce
    /// [`Signal::IceCandidate`]. Callers must not block this callback.
    ///
    /// ```no_run
    /// use nictus_core::session::{MediaSessionSignaling, Signal};
    ///
    /// struct Signaling;
    ///
    /// #[async_trait::async_trait]
    /// impl MediaSessionSignaling for Signaling {
    ///     fn on_signal(&self, signal: Signal) {
    ///         // Forward the signal through an application-owned channel.
    ///         println!("{signal:?}");
    ///     }
    ///
    ///     async fn recv_signal(&self) -> Option<Signal> {
    ///         std::future::pending().await
    ///     }
    /// }
    /// ```
    fn on_signal(&self, signal: Signal);

    /// Waits for the next remote signaling message.
    ///
    /// The session polls this method in the background and applies offers,
    /// answers, and ICE candidates as they arrive. Return `None` when the
    /// application's signaling input is closed.
    async fn recv_signal(&self) -> Option<Signal>;

    /// Receives media-stream state changes.
    #[allow(unused_variables)]
    fn on_state_change(&self, state: MediaSessionState) {}

    /// Receives asynchronous media or connection failures.
    #[allow(unused_variables)]
    fn on_error(&self, message: &str) {}
}

type InputHandler = dyn Fn(InputMessage) + Send + Sync;

struct SessionInputSink {
    handler: Arc<InputHandler>,
}

impl Sink for SessionInputSink {
    fn sink(&self, bytes: &[u8]) -> bool {
        let Ok(message) = InputMessage::from_msgpack(bytes) else {
            tracing::warn!(target: "input", "discarding invalid remote input message");

            return false;
        };

        (self.handler)(message);

        true
    }

    fn close(&self) {}
}

struct SessionInputChannel {
    channel: RTCDataChannel,
    _listener: SinkListener,
}

#[derive(Default)]
struct InputChannelStore {
    channels: Mutex<Vec<Arc<SessionInputChannel>>>,
}

type InputChannels = Arc<InputChannelStore>;

/// Cloneable handle for publishing host input state to the browser.
///
/// Native capture and engine integrations use this handle to report state that
/// affects browser pointer behavior without accessing the underlying WebRTC
/// data channel. The handle does not keep the session alive; once the session
/// is dropped, publications return `false`.
#[derive(Clone)]
pub struct HostCursorPublisher {
    channels: Weak<InputChannelStore>,
}

impl HostCursorPublisher {
    fn new(channels: &InputChannels) -> Self {
        Self {
            channels: Arc::downgrade(channels),
        }
    }

    /// Publishes the current host cursor visibility.
    ///
    /// Returns `true` when at least one open input channel was found and the
    /// MessagePack message was handed to its native data channel. It does not
    /// report remote delivery. Periodic callers may ignore the result because a
    /// later update will synchronize a newly attached or temporarily
    /// interrupted channel. The method does not wait for network transmission.
    ///
    /// ```no_run
    /// use nictus_core::{input::HostCursorState, session::HostCursorPublisher};
    ///
    /// fn report_hidden(publisher: &HostCursorPublisher) {
    ///     publisher.publish_cursor_state(HostCursorState::new(false));
    /// }
    /// ```
    pub fn publish_cursor_state(&self, state: HostCursorState) -> bool {
        let Some(store) = self.channels.upgrade() else {
            return false;
        };

        let message = HostCursorStateMessage::new(state);
        let payload = match rmp_serde::to_vec_named(&message) {
            Ok(payload) => payload,
            Err(error) => {
                tracing::error!(
                    target: "input",
                    %error,
                    "failed to encode host cursor state"
                );

                return false;
            }
        };

        // Clone only the lightweight handles under the lock. Native sends and
        // future channel teardown must not hold the channel-list mutex.
        let channels = store.channels.lock().clone();
        let mut published = false;
        for channel in channels {
            if channel.channel.get_state() == DataState::DataStateOpen {
                channel.channel.send(&payload);
                published = true;
            }
        }

        published
    }
}

/// Cloneable handle for publishing media frames to one session.
///
/// Frames are discarded while WebRTC is not connected. Capture integrations and
/// external frame producers should keep this handle on their media thread and
/// publish frames without borrowing the owning [`MediaSession`].
#[derive(Clone)]
pub struct MediaPublisher {
    video_track: Arc<MediaStreamTrack<VideoTrack>>,
    audio_track: Option<Arc<MediaStreamTrack<AudioTrack>>>,
    active: Arc<AtomicBool>,
}

impl MediaPublisher {
    fn new(
        video_track: Arc<MediaStreamTrack<VideoTrack>>,
        audio_track: Option<Arc<MediaStreamTrack<AudioTrack>>>,
        active: Arc<AtomicBool>,
    ) -> Self {
        Self {
            video_track,
            audio_track,
            active,
        }
    }

    /// Returns whether WebRTC currently accepts media.
    ///
    /// ```no_run
    /// use nictus_core::session::MediaPublisher;
    ///
    /// fn should_capture(publisher: &MediaPublisher) -> bool {
    ///     publisher.is_active()
    /// }
    /// ```
    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    /// Publishes one video frame.
    ///
    /// Returns `false` when the session is not connected or WebRTC rejects the
    /// frame.
    ///
    /// ```no_run
    /// use nictus_core::{media::VideoFrame, session::MediaPublisher};
    ///
    /// fn publish(publisher: &MediaPublisher, frame: &VideoFrame) {
    ///     if !publisher.publish_video(frame) {
    ///         eprintln!("frame was dropped");
    ///     }
    /// }
    /// ```
    pub fn publish_video(&self, frame: &VideoFrame) -> bool {
        self.is_active() && self.video_track.add_frame(frame)
    }

    /// Publishes one audio frame.
    ///
    /// Returns `false` when the session is not connected or no audio track was
    /// created.
    ///
    /// ```no_run
    /// use nictus_core::{media::AudioFrame, session::MediaPublisher};
    ///
    /// fn publish(publisher: &MediaPublisher, frame: &AudioFrame) {
    ///     if !publisher.publish_audio(frame) {
    ///         eprintln!("audio was dropped or is disabled");
    ///     }
    /// }
    /// ```
    pub fn publish_audio(&self, frame: &AudioFrame) -> bool {
        if !self.is_active() {
            return false;
        }

        let Some(track) = &self.audio_track else {
            return false;
        };

        track.add_frame(frame);

        true
    }
}

/// One active WebRTC media session independent of its media source.
///
/// Monitor and window capture is layered over this type by
/// [`crate::session::capture`]. Engines can instead retain
/// [`MediaSession::publisher`] and publish native frames directly.
pub struct MediaSession {
    config: MediaSessionConfig,
    signaling: Arc<dyn MediaSessionSignaling>,
    publisher: MediaPublisher,
    host_cursor: HostCursorPublisher,
    input_handler: Arc<Mutex<Option<Arc<InputHandler>>>>,
    graphics: Arc<Graphics>,
    peer: Arc<RTCPeerConnection>,
    signaling_worker: Option<tokio::task::JoinHandle<()>>,
}

impl MediaSession {
    /// Returns the underlying WebRTC peer connection.
    pub fn peer(&self) -> &RTCPeerConnection {
        &self.peer
    }

    /// Returns the configuration used to create this stream.
    ///
    /// ```no_run
    /// use nictus_core::session::MediaSession;
    ///
    /// fn describe(session: &MediaSession) {
    ///     let config = session.config();
    ///     println!("{}: {:?}", config.id, config.video);
    /// }
    /// ```
    pub fn config(&self) -> &MediaSessionConfig {
        &self.config
    }

    /// Returns a cloneable handle for publishing video and audio frames.
    ///
    /// ```no_run
    /// use nictus_core::session::MediaSession;
    ///
    /// fn publisher_for_thread(session: &MediaSession) {
    ///     let publisher = session.publisher();
    ///     std::thread::spawn(move || {
    ///         // Publish native frames through `publisher` on the producer thread.
    ///         drop(publisher);
    ///     });
    /// }
    /// ```
    pub fn publisher(&self) -> MediaPublisher {
        self.publisher.clone()
    }

    /// Returns a cloneable handle for publishing host cursor state.
    ///
    /// ```no_run
    /// use nictus_core::{input::HostCursorState, session::MediaSession};
    ///
    /// fn report(session: &MediaSession) {
    ///     session
    ///         .host_cursor_publisher()
    ///         .publish_cursor_state(HostCursorState::new(false));
    /// }
    /// ```
    pub fn host_cursor_publisher(&self) -> HostCursorPublisher {
        self.host_cursor.clone()
    }

    /// Returns the graphics device used by this session's encoders.
    ///
    /// ```no_run
    /// use nictus_core::session::MediaSession;
    ///
    /// fn inspect(session: &MediaSession) {
    ///     let _device = session.graphics().device();
    /// }
    /// ```
    pub fn graphics(&self) -> &Arc<Graphics> {
        &self.graphics
    }

    /// Publishes one video frame directly through this session.
    ///
    /// ```no_run
    /// use nictus_core::{media::VideoFrame, session::MediaSession};
    ///
    /// fn publish(session: &MediaSession, frame: &VideoFrame) {
    ///     session.publish_video(frame);
    /// }
    /// ```
    pub fn publish_video(&self, frame: &VideoFrame) -> bool {
        self.publisher.publish_video(frame)
    }

    /// Publishes one audio frame directly through this session.
    ///
    /// ```no_run
    /// use nictus_core::{media::AudioFrame, session::MediaSession};
    ///
    /// fn publish(session: &MediaSession, frame: &AudioFrame) {
    ///     session.publish_audio(frame);
    /// }
    /// ```
    pub fn publish_audio(&self, frame: &AudioFrame) -> bool {
        self.publisher.publish_audio(frame)
    }

    pub(crate) fn signaling(&self) -> Arc<dyn MediaSessionSignaling> {
        self.signaling.clone()
    }

    /// Installs the handler that receives remote keyboard and mouse input.
    ///
    /// The handler runs on a WebRTC worker thread and must return quickly.
    /// Install it before negotiation or a remote offer arrives: only an `input`
    /// data channel observed while a handler is installed is attached.
    /// Replacing the handler affects channels attached afterward; existing
    /// channels retain the handler that was installed when they attached.
    ///
    /// ```no_run
    /// use nictus_core::{input::InputMessage, session::MediaSession};
    ///
    /// fn install(session: &MediaSession) {
    ///     session.set_input_handler(|message: InputMessage| {
    ///         // Copy or enqueue the event for the application's input system.
    ///         drop(message);
    ///     });
    /// }
    /// ```
    pub fn set_input_handler<F>(&self, handler: F)
    where
        F: Fn(InputMessage) + Send + Sync + 'static,
    {
        *self.input_handler.lock() = Some(Arc::new(handler));
    }
}

impl Drop for MediaSession {
    fn drop(&mut self) {
        self.publisher.active.store(false, Ordering::Release);
        if let Some(task) = self.signaling_worker.take() {
            task.abort();
        }

        tracing::info!(
            target: "nictus",
            session_id = %self.config.id,
            "dropping media session and WebRTC resources"
        );
    }
}

struct MediaSessionObserver {
    session_id: Arc<str>,
    signaling: Arc<dyn MediaSessionSignaling>,
    media_active: Arc<AtomicBool>,
    input_handler: Arc<Mutex<Option<Arc<InputHandler>>>>,
    input_channels: InputChannels,
}

impl RTCPeerConnectionObserver for MediaSessionObserver {
    fn on_connection_change(&self, state: PeerConnectionState) {
        let state: MediaSessionState = state.into();

        tracing::info!(
            target: "rtc",
            session_id = %self.session_id,
            state = ?state,
            "WebRTC media session state changed"
        );

        self.signaling.on_state_change(state);
        self.media_active
            .store(state == MediaSessionState::Connected, Ordering::Release);
    }

    fn on_ice_candidate(&self, candidate: RTCIceCandidate) {
        self.signaling.on_signal(Signal::IceCandidate(candidate));
    }

    fn on_data_channel(&self, channel: RTCDataChannel) {
        if channel.label() != "input" {
            return;
        }

        let handler = self.input_handler.lock().clone();
        if let Some(handler) = handler {
            let listener = channel.register_sink(SessionInputSink { handler });
            self.input_channels
                .channels
                .lock()
                .push(Arc::new(SessionInputChannel {
                    channel,
                    _listener: listener,
                }));

            tracing::info!(
                target: "input",
                session_id = %self.session_id,
                "remote input data channel attached"
            );
        }
    }
}

/// Creates one source-agnostic media session.
///
/// Media submitted before WebRTC reports the peer connection as connected is
/// discarded. Remote signals are read through
/// [`MediaSessionSignaling::recv_signal`], and local signals are delivered
/// through [`MediaSessionSignaling::on_signal`].
///
/// Applications that own frame production use this path through
/// [`Nictus::create_media_session`](crate::Nictus::create_media_session).
///
/// The application must call [`crate::initialize`] before this function.
///
/// ```no_run
/// use nictus_core::{
///     codec::VideoCodecId,
///     Nictus,
///     session::{
///         MediaSessionConfig,
///         MediaSessionError,
///         MediaSessionSignaling,
///         Signal,
///         VideoResolution,
///         VideoStreamConfig,
///     },
/// };
///
/// struct Signaling;
///
/// #[async_trait::async_trait]
/// impl MediaSessionSignaling for Signaling {
///     fn on_signal(&self, signal: Signal) {
///         // Deliver this through the application's signaling transport.
///         println!("{signal:?}");
///     }
///
///     async fn recv_signal(&self) -> Option<Signal> {
///         std::future::pending().await
///     }
/// }
///
/// # async fn run() -> Result<(), MediaSessionError> {
/// nictus_core::initialize();
/// let nictus = Nictus::new()?;
/// let mut config = MediaSessionConfig::new(
///     "custom-source",
///     VideoStreamConfig {
///         codec: VideoCodecId::AVC,
///         resolution: VideoResolution {
///             width: 1920,
///             height: 1080,
///         },
///         fps: 60,
///         min_bitrate_kbps: 1_000,
///         bitrate_kbps: 8_000,
///         max_bitrate_kbps: 12_000,
///     },
/// );
/// config.active_offer = true;
/// let mut media_session = nictus
///     .create_media_session(config, Signaling)
///     .await?;
/// let publisher = media_session.publisher();
/// // Publish a `nictus_core::media::VideoFrame` with `publisher.publish_video`.
/// drop(media_session);
/// # Ok(())
/// # }
/// ```
pub async fn create_media_session<H>(
    mut config: MediaSessionConfig,
    signaling: H,
    graphics: Arc<Graphics>,
) -> Result<MediaSession>
where
    H: MediaSessionSignaling + 'static,
{
    let session_id = config.id.clone();

    config.validate()?;
    config.select_encoder(&graphics)?;

    let (min_bitrate_bps, start_bitrate_bps, max_bitrate_bps) = config
        .video
        .bitrate_range_bps()
        .ok_or(MediaSessionError::InvalidBitrate)?;

    tracing::info!(
        target: "nictus",
        session_id = %session_id,
        config = ?config,
        video = ?config.video,
        ice_servers = config.ice_servers.len(),
        "starting media session"
    );

    let signaling: Arc<dyn MediaSessionSignaling> = Arc::new(signaling);
    let video_track = Arc::new(MediaStreamTrack::<VideoTrack>::new("video")?);
    let audio_track = config
        .audio_enabled
        .then(|| MediaStreamTrack::<AudioTrack>::new("audio"))
        .transpose()?
        .map(Arc::new);

    let media_active = Arc::new(AtomicBool::new(false));
    let publisher = MediaPublisher::new(
        video_track.clone(),
        audio_track.clone(),
        media_active.clone(),
    );

    let input_handler = Arc::new(Mutex::new(None));
    let input_channels = Arc::new(InputChannelStore::default());
    let host_cursor = HostCursorPublisher::new(&input_channels);

    let observer = MediaSessionObserver {
        session_id: Arc::from(session_id.as_str()),
        signaling: signaling.clone(),
        media_active,
        input_handler: input_handler.clone(),
        input_channels: input_channels.clone(),
    };

    let mut rtc_configuration = RTCConfigurationBuilder::default()
        .set_ice_servers(config.ice_servers.clone())
        .set_pacer_burst_interval_ms(config.pacer_burst_interval_ms);

    if let Some(ref field_trials) = config.field_trials {
        rtc_configuration = rtc_configuration.set_field_trials(field_trials.clone());
    }

    let rtc = rtc_configuration.build();
    let encoder_factory = config.encoder_implementation.map(|codec| {
        Box::new(NictusVideoEncoderFactory::new(
            codec,
            config.video.codec,
            graphics.clone(),
        )) as Box<dyn IVideoEncoderFactory>
    });

    let peer = Arc::new(RTCPeerConnection::new(
        &rtc,
        RTCVideoCodecFactories {
            encoder: encoder_factory,
            ..Default::default()
        },
        observer,
    )?);

    if !peer.set_bitrate(RTCBitrateSettings {
        min_bitrate_bps: Some(min_bitrate_bps),
        start_bitrate_bps: Some(start_bitrate_bps),
        max_bitrate_bps: Some(max_bitrate_bps),
    }) {
        return Err(RTCError::SetBitrateFailed.into());
    }

    if let Some(audio_track) = &audio_track {
        peer.add_track(audio_track.as_ref().clone(), "stream")
            .await?;
    }

    peer.add_video_track(
        video_track.as_ref().clone(),
        "stream",
        VideoSenderParameters {
            max_bitrate_bps,
            max_framerate: f64::from(config.video.fps),
            min_bitrate_bps,
        },
    )
    .await?;

    if config.active_offer {
        let offer = peer.create_offer().await?;
        peer.set_local_description(offer.clone()).await?;
        signaling.on_signal(Signal::Offer(offer));

        tracing::info!(
            target: "rtc",
            session_id = %session_id,
            "WebRTC offer created and delivered"
        );
    }

    let signaling_worker = {
        let peer = peer.clone();
        let signaling = signaling.clone();

        Some(tokio::spawn(async move {
            let mut remote_description_set = false;
            let mut pending_ice_candidates = Vec::new();

            while let Some(signal) = signaling.recv_signal().await {
                if let Err(error) = poll_signaling(
                    &session_id,
                    &peer,
                    &signaling,
                    signal,
                    &mut remote_description_set,
                    &mut pending_ice_candidates,
                )
                .await
                {
                    tracing::error!(
                        target: "rtc",
                        session_id = %session_id,
                        %error,
                        "failed to apply remote WebRTC signal"
                    );

                    signaling.on_error(&error.to_string());
                }
            }
        }))
    };

    tracing::info!(
        target: "nictus",
        session_id = %config.id,
        video = ?config.video,
        encoder = ?config.encoder_implementation,
        active_offer = config.active_offer,
        "media session started"
    );

    Ok(MediaSession {
        config,
        signaling,
        publisher,
        host_cursor,
        input_handler,
        graphics,
        peer,
        signaling_worker,
    })
}

async fn poll_signaling(
    session_id: &str,
    peer: &RTCPeerConnection,
    signaling: &Arc<dyn MediaSessionSignaling>,
    signal: Signal,
    remote_description_set: &mut bool,
    pending_ice_candidates: &mut Vec<RTCIceCandidate>,
) -> Result<()> {
    let description_applied = match signal {
        Signal::Offer(offer) => {
            peer.set_remote_description(offer).await?;

            let answer = peer.create_answer().await?;
            peer.set_local_description(answer.clone()).await?;
            signaling.on_signal(Signal::Answer(answer));

            tracing::info!(
                target: "rtc",
                session_id = %session_id,
                "remote WebRTC offer applied and answer delivered"
            );

            true
        }
        Signal::Answer(answer) => {
            peer.set_remote_description(answer).await?;

            tracing::info!(
                target: "rtc",
                session_id = %session_id,
                "remote WebRTC answer applied"
            );

            true
        }
        Signal::IceCandidate(candidate) => {
            if !*remote_description_set {
                pending_ice_candidates.push(candidate);
            } else {
                peer.add_ice_candidate(candidate).await?;
            }

            false
        }
    };

    if description_applied {
        *remote_description_set = true;
        for candidate in pending_ice_candidates.drain(..) {
            peer.add_ice_candidate(candidate).await?;
        }
    }

    Ok(())
}
