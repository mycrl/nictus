//! One source-agnostic Nictus media session.
//!
//! The session owns WebRTC tracks and the signaling state machine.
//! Applications provide a [`MediaSessionSignaling`] implementation, exchange
//! the descriptions and candidates produced by [`MediaSession`], and submit
//! frames through [`MediaPublisher`]. Monitor and window capture is provided
//! by [`crate::session::capture`].

pub mod capture;
pub mod encoder;

use std::{
    mem,
    result::Result as StdResult,
    str::FromStr,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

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

const MIN_VIDEO_BITRATE_BPS: u32 = 500_000;

/// One STUN or TURN server used during ICE.
pub type IceServer = RTCIceServer;

/// One supported output resolution.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoStreamConfig {
    /// Codec used to encode the session.
    pub codec: VideoCodecId,
    /// Output resolution.
    pub resolution: VideoResolution,
    /// Maximum output frame rate.
    pub fps: u32,
    /// Maximum target bitrate in kilobits per second.
    pub bitrate_kbps: u32,
}

/// Which part of an offer/answer exchange a description represents.
pub type SessionDescriptionType = RTCSessionDescriptionType;

/// One SDP offer, answer, provisional answer, or rollback.
pub type SessionDescription = RTCSessionDescription;

/// One ICE candidate.
pub type IceCandidate = RTCIceCandidate;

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
    /// Opaque application session identifier.
    pub id: String,
    /// Selected video stream configuration.
    pub video: VideoStreamConfig,
    /// Whether to create and advertise an outgoing audio track.
    pub audio_enabled: bool,
    /// ICE servers supplied by the application.
    pub ice_servers: Vec<IceServer>,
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
    ///         bitrate_kbps: 8_000,
    ///     },
    /// );
    /// config.audio_enabled = true;
    /// config.ice_candidate_pool_size = 8;
    /// ```
    pub fn new(id: impl Into<String>, video: VideoStreamConfig) -> Self {
        Self {
            id: id.into(),
            video,
            audio_enabled: false,
            ice_servers: Vec::new(),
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

        if self.video.bitrate_kbps == 0 {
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
pub trait MediaSessionSignaling: Send + Sync + 'static {
    /// Receives a signaling message generated by the SDK.
    ///
    /// Deliver this message through the application's signaling transport. When
    /// the SDK answers a remote offer, the callback receives
    /// [`Signal::Answer`]. Local ICE candidates produce
    /// [`Signal::IceCandidate`]. Callers must not block this callback.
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
    peer: RTCPeerConnection,
    remote_description: bool,
    pending_candidates: Vec<IceCandidate>,
}

impl MediaSession {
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
        self.signaling.on_signal(Signal::Offer(offer));

        tracing::info!(
            target: "rtc",
            session_id = %self.config.id,
            "WebRTC offer created and delivered"
        );

        Ok(())
    }

    /// Handles one signaling message received from the application.
    ///
    /// It applies answers and ICE candidates, or creates and applies an answer
    /// when the application supplied an offer.
    ///
    /// ICE candidates that arrive before a remote offer or answer are queued
    /// and applied after that description succeeds. Only one remote description
    /// is accepted for the lifetime of this session.
    ///
    /// This is the input direction. Messages produced while handling the input
    /// are delivered through [`MediaSessionSignaling::on_signal`].
    ///
    /// ```no_run
    /// use nictus_core::session::{IceCandidate, MediaSession, MediaSessionError, Signal};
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
                self.signaling.on_signal(Signal::Answer(answer));

                tracing::info!(
                    target: "rtc",
                    session_id = %self.config.id,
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
                    session_id = %self.config.id,
                    "remote WebRTC answer applied"
                );
            }
            Signal::IceCandidate(candidate) => {
                if self.remote_description {
                    self.peer().add_ice_candidate(candidate).await?;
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

        self.peer.set_remote_description(description).await?;

        self.remote_description = true;

        for candidate in mem::take(&mut self.pending_candidates) {
            self.peer().add_ice_candidate(candidate).await?;
        }

        Ok(())
    }

    fn peer(&self) -> &RTCPeerConnection {
        &self.peer
    }
}

impl Drop for MediaSession {
    fn drop(&mut self) {
        self.publisher.active.store(false, Ordering::Release);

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
/// discarded. Remote signals are passed to [`MediaSession::on_signal`]. Signals
/// produced while handling them are
/// delivered through [`MediaSessionSignaling::on_signal`].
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
/// impl MediaSessionSignaling for Signaling {
///     fn on_signal(&self, signal: Signal) {
///         // Deliver this through the application's signaling transport.
///         println!("{signal:?}");
///     }
/// }
///
/// # async fn run() -> Result<(), MediaSessionError> {
/// nictus_core::initialize();
/// let nictus = Nictus::new()?;
/// let config = MediaSessionConfig::new(
///     "custom-source",
///     VideoStreamConfig {
///         codec: VideoCodecId::AVC,
///         resolution: VideoResolution {
///             width: 1920,
///             height: 1080,
///         },
///         fps: 60,
///         bitrate_kbps: 8_000,
///     },
/// );
/// let mut media_session = nictus
///     .create_media_session(config, Signaling)
///     .await?;
/// let publisher = media_session.publisher();
/// // Publish a `nictus_core::media::VideoFrame` with `publisher.publish_video`.
/// // Call `media_session.start().await?` instead when this side is the offerer.
/// // Forward every remote signal to the SDK:
/// // media_session.on_signal(signal).await?;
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
    config.validate()?;
    config.select_encoder(&graphics)?;

    tracing::info!(
        target: "nictus",
        session_id = %config.id,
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

    let ice_candidate_pool_size = config.ice_candidate_pool_size;
    let pacer_burst_interval_ms = config.pacer_burst_interval_ms;
    let field_trials = config.field_trials.clone();
    let bitrate_settings = config.bitrate_settings;
    let encoder_implementation = config.encoder_implementation;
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
        session_id: Arc::from(config.id.as_str()),
        signaling: signaling.clone(),
        media_active,
        input_handler: input_handler.clone(),
        input_channels: input_channels.clone(),
    };

    let mut rtc_configuration = RTCConfigurationBuilder::default()
        .set_ice_servers(config.ice_servers.clone())
        .set_ice_candidate_pool_size(ice_candidate_pool_size)
        .set_pacer_burst_interval_ms(pacer_burst_interval_ms);

    if let Some(field_trials) = field_trials {
        rtc_configuration = rtc_configuration.set_field_trials(field_trials);
    }

    let rtc = rtc_configuration.build();
    let encoder_factory = encoder_implementation.map(|codec| {
        Box::new(NictusVideoEncoderFactory::new(
            codec,
            config.video.codec,
            graphics.clone(),
        )) as Box<dyn IVideoEncoderFactory>
    });

    let peer = RTCPeerConnection::new(
        &rtc,
        RTCVideoCodecFactories {
            encoder: encoder_factory,
            ..Default::default()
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

    let max_bitrate_bps = config.video.bitrate_kbps.saturating_mul(1000);
    peer.add_video_track(
        video_track.as_ref().clone(),
        "stream",
        VideoSenderParameters {
            min_bitrate_bps: max_bitrate_bps.min(MIN_VIDEO_BITRATE_BPS),
            max_bitrate_bps,
            max_framerate: f64::from(config.video.fps),
        },
    )
    .await?;

    tracing::info!(
        target: "nictus",
        session_id = %config.id,
        video = ?config.video,
        encoder = ?encoder_implementation,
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
        remote_description: false,
        pending_candidates: Vec::new(),
    })
}
