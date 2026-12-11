//! One source-agnostic Nictus media session.
//!
//! The session owns WebRTC tracks and the signaling state machine.
//! Applications provide a [`MediaSessionSignaling`] implementation, exchange
//! the descriptions and candidates produced by [`MediaSession`], and submit
//! frames through [`MediaSessionMedia`]. Desktop capture is provided by the
//! separate [`crate::desktop`] adapter.

use std::{
    mem,
    result::Result as StdResult,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

use crate::{
    adapter::{NictusVideoEncoderFactory, VideoCodecCatalog},
    codec::{
        AudioFrame, VideoCodec as EncoderImplementation, VideoCodecId, VideoCodecType, VideoFrame,
    },
    cxx::streamer::{DataState, PeerConnectionState},
    hal::{Graphics, GraphicsError},
    input::{HostCursorState, HostCursorStateMessage, InputMessage},
    streamer::{
        VideoResolution as StreamerVideoResolution, VideoSettings as StreamerVideoSettings,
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
};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

const MIN_VIDEO_BITRATE_BPS: u32 = 500_000;

/// Video codec selected for a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VideoCodec {
    /// H.264/AVC.
    H264,
    /// H.265/HEVC.
    Hevc,
    /// AV1.
    Av1,
}

impl From<VideoCodec> for VideoCodecId {
    fn from(codec: VideoCodec) -> Self {
        match codec {
            VideoCodec::H264 => Self::AVC,
            VideoCodec::Hevc => Self::HEVC,
            VideoCodec::Av1 => Self::AV1,
        }
    }
}

/// Encoded video dimensions.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoResolution {
    /// Visible width in pixels.
    pub width: u32,
    /// Visible height in pixels.
    pub height: u32,
}

impl From<VideoResolution> for StreamerVideoResolution {
    fn from(resolution: VideoResolution) -> Self {
        Self {
            width: resolution.width,
            height: resolution.height,
        }
    }
}

/// Video settings for one session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoSettings {
    /// Codec used by the outgoing stream.
    pub codec: VideoCodec,
    /// Output resolution.
    pub resolution: VideoResolution,
    /// Maximum output frame rate.
    pub fps: u32,
    /// Maximum target bitrate in kilobits per second.
    pub bitrate_kbps: u32,
}

impl From<VideoSettings> for StreamerVideoSettings {
    fn from(settings: VideoSettings) -> Self {
        Self {
            codec: settings.codec.into(),
            resolution: settings.resolution.into(),
            fps: settings.fps,
            bitrate_kbps: settings.bitrate_kbps,
        }
    }
}

/// One STUN or TURN server used during ICE.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IceServer {
    /// STUN or TURN URLs.
    pub urls: Vec<String>,
    /// Optional TURN username.
    pub username: Option<String>,
    /// Optional TURN credential.
    pub credential: Option<String>,
}

impl From<IceServer> for RTCIceServer {
    fn from(server: IceServer) -> Self {
        Self {
            urls: server.urls,
            username: server.username,
            credential: server.credential,
        }
    }
}

impl From<RTCIceServer> for IceServer {
    fn from(server: RTCIceServer) -> Self {
        Self {
            urls: server.urls,
            username: server.username,
            credential: server.credential,
        }
    }
}

/// Application-supplied metadata and media configuration for one core session.
///
/// The identifier is opaque to the core and is not interpreted as a node or
/// server-side session identifier.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    /// Opaque application session identifier.
    pub id: String,
    /// Requested video configuration.
    pub settings: VideoSettings,
    /// ICE servers supplied by the application.
    pub ice_servers: Vec<IceServer>,
}

/// Which part of an offer/answer exchange a description represents.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionDescriptionType {
    /// Initial offer.
    Offer,
    /// Provisional answer.
    #[serde(rename = "pranswer")]
    PrAnswer,
    /// Final answer.
    Answer,
    /// Return to the previous stable state.
    Rollback,
}

impl From<SessionDescriptionType> for RTCSessionDescriptionType {
    fn from(kind: SessionDescriptionType) -> Self {
        match kind {
            SessionDescriptionType::Offer => Self::Offer,
            SessionDescriptionType::PrAnswer => Self::PrAnswer,
            SessionDescriptionType::Answer => Self::Answer,
            SessionDescriptionType::Rollback => Self::Rollback,
        }
    }
}

impl From<RTCSessionDescriptionType> for SessionDescriptionType {
    fn from(kind: RTCSessionDescriptionType) -> Self {
        match kind {
            RTCSessionDescriptionType::Offer => Self::Offer,
            RTCSessionDescriptionType::PrAnswer => Self::PrAnswer,
            RTCSessionDescriptionType::Answer => Self::Answer,
            RTCSessionDescriptionType::Rollback => Self::Rollback,
        }
    }
}

/// One SDP offer, answer, provisional answer, or rollback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionDescription {
    /// Description kind.
    pub kind: SessionDescriptionType,
    /// SDP text.
    pub sdp: String,
}

impl From<SessionDescription> for RTCSessionDescription {
    fn from(description: SessionDescription) -> Self {
        Self {
            kind: description.kind.into(),
            sdp: description.sdp,
        }
    }
}

impl From<RTCSessionDescription> for SessionDescription {
    fn from(description: RTCSessionDescription) -> Self {
        Self {
            kind: description.kind.into(),
            sdp: description.sdp,
        }
    }
}

/// One ICE candidate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IceCandidate {
    /// SDP candidate attribute.
    pub candidate: String,
    /// Media-section identification tag.
    pub sdp_mid: String,
    /// Zero-based media-section index.
    pub sdp_mline_index: u8,
}

impl From<IceCandidate> for RTCIceCandidate {
    fn from(candidate: IceCandidate) -> Self {
        Self {
            candidate: candidate.candidate,
            sdp_mid: candidate.sdp_mid,
            sdp_mline_index: candidate.sdp_mline_index,
        }
    }
}

impl From<RTCIceCandidate> for IceCandidate {
    fn from(candidate: RTCIceCandidate) -> Self {
        Self {
            candidate: candidate.candidate,
            sdp_mid: candidate.sdp_mid,
            sdp_mline_index: candidate.sdp_mline_index,
        }
    }
}

/// Signaling message emitted or accepted by a core media session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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

    /// The output bitrate is zero.
    #[error("video bitrate must be greater than zero")]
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
pub struct MediaSessionConfig {
    /// Whether to create and advertise an outgoing audio track.
    pub audio_enabled: bool,
    /// Number of ICE candidates gathered before a local description is set.
    pub ice_candidate_pool_size: u8,
    /// Pacer burst interval in milliseconds.
    ///
    /// `None` or `Some(0)` keeps WebRTC's default.
    pub pacer_burst_interval_ms: Option<u32>,
    /// WebRTC field trials applied when creating the peer connection.
    ///
    /// The SDK default prioritizes frame dropping over queue growth and enables
    /// faster bandwidth probing after congestion clears.
    pub field_trials: Option<RTCFieldTrials>,
    /// Optional send-side bandwidth constraints.
    pub bitrate_settings: Option<RTCBitrateSettings>,
    /// Exact encoder implementation, or automatic selection when `None`.
    pub encoder_implementation: Option<EncoderImplementation>,
}

impl MediaSessionConfig {
    /// Creates a configuration with default WebRTC and encoder options.
    ///
    /// ```no_run
    /// use nictus_core::session::MediaSessionConfig;
    ///
    /// let mut config = MediaSessionConfig::new();
    /// config.audio_enabled = true;
    /// config.ice_candidate_pool_size = 8;
    /// ```
    pub fn new() -> Self {
        Self {
            audio_enabled: false,
            ice_candidate_pool_size: 4,
            pacer_burst_interval_ms: None,
            field_trials: Some(Self::default_field_trials()),
            bitrate_settings: None,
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

    pub(crate) fn validate(&self, session: &SessionInfo) -> Result<()> {
        if session.settings.resolution.width == 0 || session.settings.resolution.height == 0 {
            return Err(MediaSessionError::InvalidResolution);
        }

        if !session.settings.resolution.width.is_multiple_of(2)
            || !session.settings.resolution.height.is_multiple_of(2)
        {
            return Err(MediaSessionError::OddResolution);
        }

        if session.settings.fps == 0 {
            return Err(MediaSessionError::InvalidFps);
        }

        if session.settings.bitrate_kbps == 0 {
            return Err(MediaSessionError::InvalidBitrate);
        }

        if self.encoder_implementation.is_some_and(|implementation| {
            implementation.ty() != VideoCodecType::Encoder(session.settings.codec.into())
        }) {
            return Err(MediaSessionError::InvalidEncoderImplementation);
        }

        Ok(())
    }

    fn select_encoder(&mut self, codec: VideoCodecId, graphics: &Arc<Graphics>) -> Result<()> {
        if self.encoder_implementation.is_none() {
            let implementations = VideoCodecCatalog::encoder_implementations(codec, graphics);
            self.encoder_implementation = implementations
                .iter()
                .copied()
                .find(|implementation| {
                    !matches!(implementation, EncoderImplementation::Fallback(_))
                })
                .or_else(|| implementations.into_iter().next());
        }

        if self.encoder_implementation.is_none() {
            return Err(MediaSessionError::EncoderUnavailable);
        }

        tracing::info!(
            target: "codec.lifecycle",
            codec = ?codec,
            encoder = ?self.encoder_implementation,
            "video encoder selected"
        );

        Ok(())
    }
}

impl Default for MediaSessionConfig {
    fn default() -> Self {
        Self::new()
    }
}

/// SDK lifecycle state independent of WebRTC-specific types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
pub trait MediaSessionSignaling: Send + Sync + 'static {
    /// Receives a signaling message generated by the SDK.
    ///
    /// Deliver this message through the application's signaling transport. When
    /// the SDK answers a remote offer, the callback receives [`Signal::Answer`].
    /// Local ICE candidates produce [`Signal::IceCandidate`]. Callers must not
    /// block this callback.
    ///
    /// This is the output direction. Remote messages go to
    /// [`MediaSession::on_signal`], not back to this callback.
    ///
    /// ```no_run
    /// use nictus_core::session::{MediaSessionSignaling, Signal};
    ///
    /// struct Signaling;
    ///
    /// impl MediaSessionSignaling for Signaling {
    ///     fn on_signal(&self, signal: Signal) {
    ///         // Forward the signal through an application-owned channel.
    ///         println!("{signal:?}");
    ///     }
    /// }
    /// ```
    fn on_signal(&self, signal: Signal);

    /// Receives media-stream state changes.
    #[allow(unused_variables)]
    fn on_state_change(&self, state: MediaSessionState) {}

    /// Receives asynchronous media or connection failures.
    #[allow(unused_variables)]
    fn on_error(&self, message: &str) {}
}

/// Signaling implementation that ignores all callbacks.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopMediaSessionSignaling;

impl MediaSessionSignaling for NoopMediaSessionSignaling {
    fn on_signal(&self, _signal: Signal) {}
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
/// Native desktop or engine integrations use this handle to report state that
/// affects browser pointer behavior without accessing the underlying WebRTC
/// data channel.
#[derive(Clone)]
pub struct MediaSessionInput {
    channels: Weak<InputChannelStore>,
}

impl MediaSessionInput {
    fn new(channels: &InputChannels) -> Self {
        Self {
            channels: Arc::downgrade(channels),
        }
    }

    /// Publishes the current host cursor visibility.
    ///
    /// Returns `true` when at least one open input channel accepted the
    /// MessagePack message. Periodic callers may ignore the result because a
    /// later update will synchronize a newly attached or temporarily interrupted
    /// channel. The callback does not block on the network.
    ///
    /// ```no_run
    /// use nictus_core::{
    ///     input::HostCursorState,
    ///     session::MediaSessionInput,
    /// };
    ///
    /// fn report_hidden(input: &MediaSessionInput) {
    ///     input.publish_cursor_state(HostCursorState::new(false));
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

/// Cloneable handle for submitting media frames to one session.
///
/// Frames are discarded while WebRTC is not connected. Capture integrations and
/// external frame producers should keep this handle on their media thread and
/// submit frames without borrowing the owning [`MediaSession`].
#[derive(Clone)]
pub struct MediaSessionMedia {
    video_track: Arc<MediaStreamTrack<VideoTrack>>,
    audio_track: Option<Arc<MediaStreamTrack<AudioTrack>>>,
    active: Arc<AtomicBool>,
}

impl MediaSessionMedia {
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
    /// use nictus_core::session::MediaSessionMedia;
    ///
    /// fn should_capture(media: &MediaSessionMedia) -> bool {
    ///     media.is_active()
    /// }
    /// ```
    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    /// Submits one video frame.
    ///
    /// Returns `false` when the session is not connected or WebRTC rejects the
    /// frame.
    ///
    /// ```no_run
    /// use nictus_core::{codec::VideoFrame, session::MediaSessionMedia};
    ///
    /// fn submit(media: &MediaSessionMedia, frame: &VideoFrame) {
    ///     if !media.submit_video(frame) {
    ///         eprintln!("frame was dropped");
    ///     }
    /// }
    /// ```
    pub fn submit_video(&self, frame: &VideoFrame) -> bool {
        self.is_active() && self.video_track.add_frame(frame)
    }

    /// Submits one audio frame.
    ///
    /// Returns `false` when the session is not connected or no audio track was
    /// created.
    ///
    /// ```no_run
    /// use nictus_core::{codec::AudioFrame, session::MediaSessionMedia};
    ///
    /// fn submit(media: &MediaSessionMedia, frame: &AudioFrame) {
    ///     if !media.submit_audio(frame) {
    ///         eprintln!("audio was dropped or is disabled");
    ///     }
    /// }
    /// ```
    pub fn submit_audio(&self, frame: &AudioFrame) -> bool {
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
/// Desktop capture is layered over this type by [`crate::desktop`]. Engines can
/// instead retain [`MediaSession::media`] and submit native frames directly.
pub struct MediaSession {
    session: SessionInfo,
    signaling: Arc<dyn MediaSessionSignaling>,
    media: MediaSessionMedia,
    input: MediaSessionInput,
    input_handler: Arc<Mutex<Option<Arc<InputHandler>>>>,
    graphics: Arc<Graphics>,
    peer: RTCPeerConnection,
    remote_description: bool,
    pending_candidates: Vec<IceCandidate>,
}

impl MediaSession {
    /// Returns the transport-neutral session information for this stream.
    ///
    /// ```no_run
    /// use nictus_core::session::MediaSession;
    ///
    /// fn describe(session: &MediaSession) {
    ///     let info = session.session();
    ///     println!("{}: {:?}", info.id, info.settings);
    /// }
    /// ```
    pub fn session(&self) -> &SessionInfo {
        &self.session
    }

    /// Returns a cloneable handle for submitting video and audio frames.
    ///
    /// ```no_run
    /// use nictus_core::session::MediaSession;
    ///
    /// fn media_thread_handle(session: &MediaSession) {
    ///     let media = session.media();
    ///     std::thread::spawn(move || {
    ///         // Submit native frames through `media` on the producer thread.
    ///         drop(media);
    ///     });
    /// }
    /// ```
    pub fn media(&self) -> MediaSessionMedia {
        self.media.clone()
    }

    /// Returns a cloneable handle for publishing host input state.
    ///
    /// ```no_run
    /// use nictus_core::{input::HostCursorState, session::MediaSession};
    ///
    /// fn report(session: &MediaSession) {
    ///     session
    ///         .input()
    ///         .publish_cursor_state(HostCursorState::new(false));
    /// }
    /// ```
    pub fn input(&self) -> MediaSessionInput {
        self.input.clone()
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

    /// Submits one video frame directly through this session.
    ///
    /// ```no_run
    /// use nictus_core::{codec::VideoFrame, session::MediaSession};
    ///
    /// fn submit(session: &MediaSession, frame: &VideoFrame) {
    ///     session.submit_video(frame);
    /// }
    /// ```
    pub fn submit_video(&self, frame: &VideoFrame) -> bool {
        self.media.submit_video(frame)
    }

    /// Submits one audio frame directly through this session.
    ///
    /// ```no_run
    /// use nictus_core::{codec::AudioFrame, session::MediaSession};
    ///
    /// fn submit(session: &MediaSession, frame: &AudioFrame) {
    ///     session.submit_audio(frame);
    /// }
    /// ```
    pub fn submit_audio(&self, frame: &AudioFrame) -> bool {
        self.media.submit_audio(frame)
    }

    pub(crate) fn signaling(&self) -> Arc<dyn MediaSessionSignaling> {
        self.signaling.clone()
    }

    /// Installs the handler that receives remote keyboard and mouse input.
    ///
    /// The handler runs on a WebRTC worker thread and must return quickly.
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

    /// Starts negotiation when this SDK instance is the offerer.
    ///
    /// The generated offer is delivered through
    /// [`MediaSessionSignaling::on_signal`].
    ///
    /// ```no_run
    /// use nictus_core::session::{MediaSession, MediaSessionError};
    ///
    /// async fn negotiate(session: &mut MediaSession) -> Result<(), MediaSessionError> {
    ///     session.start().await?;
    ///     Ok(())
    /// }
    /// ```
    pub async fn start(&mut self) -> Result<()> {
        let offer = self.peer.create_offer().await?;
        self.peer.set_local_description(offer.clone()).await?;
        self.signaling.on_signal(Signal::Offer(offer.into()));

        tracing::info!(
            target: "rtc",
            session_id = %self.session.id,
            "WebRTC offer created and delivered"
        );

        Ok(())
    }

    /// Handles one signaling message received from the application.
    ///
    /// It applies answers and ICE candidates, or creates and applies an answer
    /// when the application supplied an offer.
    ///
    /// This is the input direction. Messages produced while handling the input
    /// are delivered through [`MediaSessionSignaling::on_signal`].
    ///
    /// ```no_run
    /// use nictus_core::session::{
    ///     IceCandidate, MediaSession, MediaSessionError, Signal,
    /// };
    ///
    /// async fn apply(session: &mut MediaSession) -> Result<(), MediaSessionError> {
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
        match signal {
            Signal::Offer(offer) => {
                if self.remote_description {
                    return Err(MediaSessionError::RemoteDescriptionAlreadySet);
                }

                self.apply_remote_description(offer).await?;
                let answer = self.peer.create_answer().await?;
                self.peer.set_local_description(answer.clone()).await?;
                self.signaling.on_signal(Signal::Answer(answer.into()));

                tracing::info!(
                    target: "rtc",
                    session_id = %self.session.id,
                    "remote WebRTC offer applied and answer delivered"
                );
            }
            Signal::Answer(answer) => {
                if self.remote_description {
                    return Err(MediaSessionError::RemoteDescriptionAlreadySet);
                }

                self.apply_remote_description(answer).await?;

                tracing::info!(
                    target: "rtc",
                    session_id = %self.session.id,
                    "remote WebRTC answer applied"
                );
            }
            Signal::IceCandidate(candidate) => {
                if self.remote_description {
                    self.peer().add_ice_candidate(candidate.into()).await?;
                } else {
                    self.pending_candidates.push(candidate);
                }
            }
        }

        Ok(())
    }

    async fn apply_remote_description(&mut self, description: SessionDescription) -> Result<()> {
        if description.sdp.is_empty() {
            return Err(MediaSessionError::EmptySdp);
        }

        self.peer.set_remote_description(description.into()).await?;

        self.remote_description = true;

        for candidate in mem::take(&mut self.pending_candidates) {
            self.peer().add_ice_candidate(candidate.into()).await?;
        }

        Ok(())
    }

    fn peer(&self) -> &RTCPeerConnection {
        &self.peer
    }
}

impl Drop for MediaSession {
    fn drop(&mut self) {
        self.media.active.store(false, Ordering::Release);

        tracing::info!(
            target: "nictus",
            session_id = %self.session.id,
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
        self.signaling
            .on_signal(Signal::IceCandidate(candidate.into()));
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
/// discarded. Remote signals are passed to [`MediaSession::on_signal`]. Signals
/// produced while handling them are
/// delivered through [`MediaSessionSignaling::on_signal`].
///
/// The application must call [`crate::initialize`] before this function.
///
/// ```no_run
/// use nictus_core::{
///     session::{
///         MediaSessionConfig, MediaSessionError, MediaSessionSignaling, SessionInfo, Signal,
///     },
///     Nictus,
/// };
///
/// struct Signaling;
///
/// impl MediaSessionSignaling for Signaling {
///     fn on_signal(&self, signal: Signal) {
///         // Deliver this through the application's signaling transport.
///         println!("{signal:?}");
///     }
/// }
///
/// # async fn run(session: SessionInfo) -> Result<(), MediaSessionError> {
/// nictus_core::initialize();
/// let nictus = Nictus::new()?;
/// let mut media_session =
///     nictus.create_media_session(MediaSessionConfig::new(), session, Signaling).await?;
/// let media = media_session.media();
/// // Submit a [`VideoFrame`] through `media.submit_video`.
/// // Call `media_session.start().await?` instead when this side is the offerer.
/// // Forward every remote signal to the SDK:
/// // media_session.on_signal(signal).await?;
/// drop(media_session);
/// # Ok(())
/// # }
/// ```
pub async fn create_media_session<H>(
    mut config: MediaSessionConfig,
    session: SessionInfo,
    signaling: H,
    graphics: Arc<Graphics>,
) -> Result<MediaSession>
where
    H: MediaSessionSignaling + 'static,
{
    config.validate(&session)?;
    config.select_encoder(session.settings.codec.into(), &graphics)?;

    tracing::info!(
        target: "nictus",
        session_id = %session.id,
        config = ?config,
        video = ?session.settings,
        ice_servers = session.ice_servers.len(),
        "starting media session"
    );

    let signaling: Arc<dyn MediaSessionSignaling> = Arc::new(signaling);
    let video_track = Arc::new(MediaStreamTrack::<VideoTrack>::new("video")?);
    let audio_track = config
        .audio_enabled
        .then(|| MediaStreamTrack::<AudioTrack>::new("audio"))
        .transpose()?
        .map(Arc::new);

    let ice_candidate_pool_size = config.ice_candidate_pool_size;
    let pacer_burst_interval_ms = config.pacer_burst_interval_ms;
    let field_trials = config.field_trials.clone();
    let bitrate_settings = config.bitrate_settings;
    let encoder_implementation = config.encoder_implementation;
    let media_active = Arc::new(AtomicBool::new(false));
    let media = MediaSessionMedia::new(
        video_track.clone(),
        audio_track.clone(),
        media_active.clone(),
    );

    let input_handler = Arc::new(Mutex::new(None));
    let input_channels = Arc::new(InputChannelStore::default());
    let input = MediaSessionInput::new(&input_channels);

    let observer = MediaSessionObserver {
        session_id: Arc::from(session.id.as_str()),
        signaling: signaling.clone(),
        media_active,
        input_handler: input_handler.clone(),
        input_channels: input_channels.clone(),
    };

    let mut rtc_configuration = RTCConfigurationBuilder::default()
        .set_ice_servers(
            session
                .ice_servers
                .iter()
                .cloned()
                .map(Into::into)
                .collect(),
        )
        .set_ice_candidate_pool_size(ice_candidate_pool_size)
        .set_pacer_burst_interval_ms(pacer_burst_interval_ms);

    if let Some(field_trials) = field_trials {
        rtc_configuration = rtc_configuration.set_field_trials(field_trials);
    }

    let rtc = rtc_configuration.build();
    let encoder_factory = encoder_implementation.map(|codec| {
        Box::new(NictusVideoEncoderFactory::new(
            codec,
            session.settings.codec.into(),
            graphics.clone(),
        )) as Box<dyn IVideoEncoderFactory>
    });

    let peer = RTCPeerConnection::new(
        &rtc,
        RTCVideoCodecFactories {
            encoder: encoder_factory,
            decoder: None,
        },
        observer,
    )?;

    if let Some(settings) = bitrate_settings
        && !peer.set_bitrate(settings)
    {
        return Err(RTCError::SetBitrateFailed.into());
    }

    if let Some(audio_track) = &audio_track {
        peer.add_track(audio_track.as_ref().clone(), "stream")
            .await?;
    }

    let max_bitrate_bps = session.settings.bitrate_kbps.saturating_mul(1000);
    peer.add_video_track(
        video_track.as_ref().clone(),
        "stream",
        VideoSenderParameters {
            min_bitrate_bps: max_bitrate_bps.min(MIN_VIDEO_BITRATE_BPS),
            max_bitrate_bps,
            max_framerate: f64::from(session.settings.fps),
        },
    )
    .await?;

    tracing::info!(
        target: "nictus",
        session_id = %session.id,
        video = ?session.settings,
        encoder = ?encoder_implementation,
        "media session started"
    );

    Ok(MediaSession {
        session,
        signaling,
        media,
        input,
        input_handler,
        graphics,
        peer,
        remote_description: false,
        pending_candidates: Vec::new(),
    })
}
