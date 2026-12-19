//! One source-agnostic Nictus media session.
//!
//! The session owns WebRTC tracks and the signaling state machine.
//! Applications provide a [`MediaSessionSignaling`] implementation, exchange
//! the descriptions and candidates produced by [`SenderSession`], and submit
//! frames through [`SenderMediaHandle`]. Desktop capture is provided by the
//! separate [`crate::sender::desktop`] adapter.

use std::{
    result::Result as StdResult,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

use parking_lot::Mutex;

use crate::{
    codec::{
        AudioFrame, VideoCodec as EncoderImplementation, VideoCodecCatalog, VideoCodecId,
        VideoCodecType, VideoFrame,
    },
    cxx::streamer::{DataState, PeerConnectionState},
    graphics::Graphics,
    input::{HostCursorState, HostCursorStateMessage, INPUT_CHANNEL_LABEL, InputMessage},
    rtc::{
        channel::{RTCDataChannel, Sink, SinkListener},
        codec::{IVideoEncoderFactory, RTCVideoCodecFactories},
        connection::{
            RTCBitrateSettings, RTCConfigurationBuilder, RTCError, RTCFieldTrial, RTCFieldTrials,
            RTCPeerConnection,
        },
        description::{AddIceCandidateError, CreateDescriptionError, SetDescriptionError},
        observer::RTCPeerConnectionObserver,
        track::{
            AudioTrack, MediaStreamError as TrackError, MediaStreamTrack, VideoSenderParameters,
            VideoTrack,
        },
    },
    sender::encoder_adapter::NictusVideoEncoderFactory,
    session::{
        IceCandidate, MediaSessionSignaling, MediaSessionState, NegotiationError, NegotiationState,
        SessionDescription, SessionInfo, SessionObserverBridge, Signal,
    },
};

const MIN_VIDEO_BITRATE_BPS: u32 = 500_000;

/// Failure while creating, negotiating, or submitting media through a sender session.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SenderSessionError {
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
}

impl From<NegotiationError> for SenderSessionError {
    fn from(error: NegotiationError) -> Self {
        match error {
            NegotiationError::SetDescription(error) => Self::SetDescription(error),
            NegotiationError::IceCandidate(error) => Self::IceCandidate(error),
        }
    }
}

/// Result type used by sender session operations.
pub type SenderSessionResult<T> = StdResult<T, SenderSessionError>;

/// Full configuration for one media session.
#[derive(Debug)]
pub struct SenderSessionConfig {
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

impl SenderSessionConfig {
    /// Creates a configuration with default WebRTC and encoder options.
    ///
    /// ```no_run
    /// use nictus_core::sender::SenderSessionConfig;
    ///
    /// let mut config = SenderSessionConfig::new();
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

    pub(crate) fn validate(&self, session: &SessionInfo) -> SenderSessionResult<()> {
        if session.settings.resolution.width == 0 || session.settings.resolution.height == 0 {
            return Err(SenderSessionError::InvalidResolution);
        }

        if !session.settings.resolution.width.is_multiple_of(2)
            || !session.settings.resolution.height.is_multiple_of(2)
        {
            return Err(SenderSessionError::OddResolution);
        }

        if session.settings.fps == 0 {
            return Err(SenderSessionError::InvalidFps);
        }

        if session.settings.bitrate_kbps == 0 {
            return Err(SenderSessionError::InvalidBitrate);
        }

        if self.encoder_implementation.is_some_and(|implementation| {
            implementation.ty() != VideoCodecType::Encoder(session.settings.codec)
        }) {
            return Err(SenderSessionError::InvalidEncoderImplementation);
        }

        Ok(())
    }

    fn select_encoder(
        &mut self,
        codec: VideoCodecId,
        graphics: &Arc<Graphics>,
    ) -> SenderSessionResult<()> {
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
            return Err(SenderSessionError::EncoderUnavailable);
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

impl Default for SenderSessionConfig {
    fn default() -> Self {
        Self::new()
    }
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
pub struct SenderInputHandle {
    channels: Weak<InputChannelStore>,
}

impl SenderInputHandle {
    fn new(channels: &InputChannels) -> Self {
        Self {
            channels: Arc::downgrade(channels),
        }
    }

    /// Publishes the current host cursor visibility.
    ///
    /// Returns `true` when at least one open input channel accepted the
    /// MessagePack message. Periodic callers may ignore the result because a
    /// later update will synchronize a newly attached or temporarily
    /// interrupted channel. The callback does not block on the network.
    ///
    /// ```no_run
    /// use nictus_core::{input::HostCursorState, sender::session::SenderInputHandle};
    ///
    /// fn report_hidden(input: &SenderInputHandle) {
    ///     input.publish_cursor_state(HostCursorState::new(false));
    /// }
    /// ```
    pub fn publish_cursor_state(&self, state: HostCursorState) -> bool {
        let Some(store) = self.channels.upgrade() else {
            return false;
        };

        let message = HostCursorStateMessage::new(state);
        let payload = match message.to_msgpack() {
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
/// submit frames without borrowing the owning [`SenderSession`].
#[derive(Clone)]
pub struct SenderMediaHandle {
    video_track: Arc<MediaStreamTrack<VideoTrack>>,
    audio_track: Option<Arc<MediaStreamTrack<AudioTrack>>>,
    active: Arc<AtomicBool>,
}

impl SenderMediaHandle {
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
    /// use nictus_core::sender::session::SenderMediaHandle;
    ///
    /// fn should_capture(media: &SenderMediaHandle) -> bool {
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
    /// use nictus_core::{codec::VideoFrame, sender::session::SenderMediaHandle};
    ///
    /// fn submit(media: &SenderMediaHandle, frame: &VideoFrame) {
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
    /// use nictus_core::{codec::AudioFrame, sender::session::SenderMediaHandle};
    ///
    /// fn submit(media: &SenderMediaHandle, frame: &AudioFrame) {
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
/// Desktop capture is layered over this type by [`crate::sender::desktop`]. Engines can
/// instead retain [`SenderSession::media`] and submit native frames directly.
pub struct SenderSession {
    session: SessionInfo,
    signaling: Arc<dyn MediaSessionSignaling>,
    media: SenderMediaHandle,
    input: SenderInputHandle,
    input_handler: Arc<Mutex<Option<Arc<InputHandler>>>>,
    graphics: Arc<Graphics>,
    peer: RTCPeerConnection,
    negotiation: NegotiationState,
}

impl SenderSession {
    /// Returns the transport-neutral session information for this stream.
    ///
    /// ```no_run
    /// use nictus_core::sender::session::SenderSession;
    ///
    /// fn describe(session: &SenderSession) {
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
    /// use nictus_core::sender::session::SenderSession;
    ///
    /// fn media_thread_handle(session: &SenderSession) {
    ///     let media = session.media();
    ///     std::thread::spawn(move || {
    ///         // Submit native frames through `media` on the producer thread.
    ///         drop(media);
    ///     });
    /// }
    /// ```
    pub fn media(&self) -> SenderMediaHandle {
        self.media.clone()
    }

    /// Returns a cloneable handle for publishing host input state.
    ///
    /// ```no_run
    /// use nictus_core::{input::HostCursorState, sender::session::SenderSession};
    ///
    /// fn report(session: &SenderSession) {
    ///     session
    ///         .input()
    ///         .publish_cursor_state(HostCursorState::new(false));
    /// }
    /// ```
    pub fn input(&self) -> SenderInputHandle {
        self.input.clone()
    }

    /// Returns the graphics device used by this session's encoders.
    ///
    /// ```no_run
    /// use nictus_core::sender::session::SenderSession;
    ///
    /// fn inspect(session: &SenderSession) {
    ///     let _device = session.graphics().device();
    /// }
    /// ```
    pub fn graphics(&self) -> &Arc<Graphics> {
        &self.graphics
    }

    /// Submits one video frame directly through this session.
    ///
    /// ```no_run
    /// use nictus_core::{codec::VideoFrame, sender::session::SenderSession};
    ///
    /// fn submit(session: &SenderSession, frame: &VideoFrame) {
    ///     session.submit_video(frame);
    /// }
    /// ```
    pub fn submit_video(&self, frame: &VideoFrame) -> bool {
        self.media.submit_video(frame)
    }

    /// Submits one audio frame directly through this session.
    ///
    /// ```no_run
    /// use nictus_core::{codec::AudioFrame, sender::session::SenderSession};
    ///
    /// fn submit(session: &SenderSession, frame: &AudioFrame) {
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
    /// use nictus_core::{input::InputMessage, sender::session::SenderSession};
    ///
    /// fn install(session: &SenderSession) {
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
    /// use nictus_core::sender::session::{SenderSession, SenderSessionError};
    ///
    /// async fn negotiate(session: &mut SenderSession) -> Result<(), SenderSessionError> {
    ///     session.start().await?;
    ///     Ok(())
    /// }
    /// ```
    pub async fn start(&mut self) -> SenderSessionResult<()> {
        let offer = self.peer.create_offer().await?;
        self.peer.set_local_description(offer.clone()).await?;
        self.signaling.on_signal(Signal::Offer(offer));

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
    /// use nictus_core::{
    ///     sender::session::{SenderSession, SenderSessionError},
    ///     session::{IceCandidate, Signal},
    /// };
    ///
    /// async fn apply(session: &mut SenderSession) -> Result<(), SenderSessionError> {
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
    pub async fn on_signal(&mut self, signal: Signal) -> SenderSessionResult<()> {
        match signal {
            Signal::Offer(offer) => {
                if self.negotiation.remote_description_applied() {
                    return Err(SenderSessionError::RemoteDescriptionAlreadySet);
                }

                self.apply_remote_description(offer).await?;
                let answer = self.peer.create_answer().await?;
                self.peer.set_local_description(answer.clone()).await?;
                self.signaling.on_signal(Signal::Answer(answer));

                tracing::info!(
                    target: "rtc",
                    session_id = %self.session.id,
                    "remote WebRTC offer applied and answer delivered"
                );
            }
            Signal::Answer(answer) => {
                if self.negotiation.remote_description_applied() {
                    return Err(SenderSessionError::RemoteDescriptionAlreadySet);
                }

                self.apply_remote_description(answer).await?;

                tracing::info!(
                    target: "rtc",
                    session_id = %self.session.id,
                    "remote WebRTC answer applied"
                );
            }
            Signal::IceCandidate(candidate) => {
                self.negotiation
                    .add_ice_candidate(&self.peer, candidate)
                    .await?;
            }
        }

        Ok(())
    }

    async fn apply_remote_description(
        &mut self,
        description: SessionDescription,
    ) -> SenderSessionResult<()> {
        if description.sdp.is_empty() {
            return Err(SenderSessionError::EmptySdp);
        }

        self.negotiation
            .set_remote_description(&self.peer, description)
            .await?;

        Ok(())
    }
}

impl Drop for SenderSession {
    fn drop(&mut self) {
        self.media.active.store(false, Ordering::Release);

        tracing::info!(
            target: "nictus",
            session_id = %self.session.id,
            "dropping media session and WebRTC resources"
        );
    }
}

struct SenderSessionObserver {
    signaling: SessionObserverBridge,
    input_handler: Arc<Mutex<Option<Arc<InputHandler>>>>,
    input_channels: InputChannels,
}

impl RTCPeerConnectionObserver for SenderSessionObserver {
    fn on_connection_change(&self, state: PeerConnectionState) {
        self.signaling.on_connection_change(state);
    }

    fn on_ice_candidate(&self, candidate: IceCandidate) {
        self.signaling.on_ice_candidate(candidate);
    }

    fn on_data_channel(&self, channel: RTCDataChannel) {
        if channel.label() != INPUT_CHANNEL_LABEL {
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
                session_id = %self.signaling.session_id(),
                "remote input data channel attached"
            );
        }
    }
}

impl SenderSession {
    /// Creates one source-agnostic sender session.
    ///
    /// Media submitted before WebRTC reports the peer connection as connected is
    /// discarded. Remote signals are passed to [`SenderSession::on_signal`].
    /// Signals produced while handling them are delivered through
    /// [`MediaSessionSignaling::on_signal`].
    ///
    /// ```no_run
    /// use std::sync::Arc;
    ///
    /// use nictus_core::{
    ///     sender::session::{SenderSession, SenderSessionConfig, SenderSessionError},
    ///     session::{MediaSessionSignaling, SessionInfo, Signal},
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
    /// # async fn run(session: SessionInfo) -> Result<(), Box<dyn std::error::Error>> {
    /// let runtime = nictus_core::Runtime::new()?;
    /// let nictus = runtime.create_nictus()?;
    /// let mut sender = SenderSession::new(
    ///     SenderSessionConfig::new(),
    ///     session,
    ///     Signaling,
    ///     Arc::clone(nictus.graphics()),
    /// )
    /// .await?;
    /// let media = sender.media();
    /// // Submit a [`VideoFrame`] through `media.submit_video`.
    /// // Call `sender.start().await?` instead when this side is the offerer.
    /// // Forward every remote signal to the SDK:
    /// // sender.on_signal(signal).await?;
    /// drop(sender);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn new<H>(
        mut config: SenderSessionConfig,
        session: SessionInfo,
        signaling: H,
        graphics: Arc<Graphics>,
    ) -> SenderSessionResult<Self>
    where
        H: MediaSessionSignaling + 'static,
    {
        config.validate(&session)?;
        config.select_encoder(session.settings.codec, &graphics)?;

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
        let media = SenderMediaHandle::new(
            video_track.clone(),
            audio_track.clone(),
            media_active.clone(),
        );

        let input_handler = Arc::new(Mutex::new(None));
        let input_channels = Arc::new(InputChannelStore::default());
        let input = SenderInputHandle::new(&input_channels);

        let observer_media_active = Arc::clone(&media_active);
        let observer = SenderSessionObserver {
            signaling: SessionObserverBridge::new(
                Arc::from(session.id.as_str()),
                signaling.clone(),
                Some(Arc::new(move |state| {
                    observer_media_active
                        .store(state == MediaSessionState::Connected, Ordering::Release);
                })),
            ),
            input_handler: input_handler.clone(),
            input_channels: input_channels.clone(),
        };

        let mut rtc_configuration = RTCConfigurationBuilder::default()
            .set_ice_servers(session.ice_servers.clone())
            .set_ice_candidate_pool_size(ice_candidate_pool_size)
            .set_pacer_burst_interval_ms(pacer_burst_interval_ms);

        if let Some(field_trials) = field_trials {
            rtc_configuration = rtc_configuration.set_field_trials(field_trials);
        }

        let rtc = rtc_configuration.build();
        let encoder_factory = encoder_implementation.map(|codec| {
            Box::new(NictusVideoEncoderFactory::new(
                codec,
                session.settings.codec,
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

        Ok(Self {
            session,
            signaling,
            media,
            input,
            input_handler,
            graphics,
            peer,
            negotiation: NegotiationState::default(),
        })
    }
}
