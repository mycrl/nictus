//! Native receiver session over the shared WebRTC transport.

use std::{result::Result as StdResult, sync::Arc};

use parking_lot::Mutex;

use crate::{
    codec::{AudioFrame, DecodedVideoFrame, VideoCodecId},
    cxx::streamer::DataState,
    graphics::Graphics,
    input::{HostCursorState, HostCursorStateMessage, INPUT_CHANNEL_LABEL, InputMessage},
    receiver::{
        NictusVideoDecoderFactory,
        input::ReceiverInputSender,
        stats::{ReceiverStats, ReceiverStatsError, ReceiverStatsReader},
    },
    rtc::{
        channel::{DataChannelError, RTCDataChannel, Sink, SinkListener},
        codec::RTCVideoCodecFactories,
        connection::{
            RTCConfigurationBuilder, RTCError, RTCMediaType, RTCPeerConnection,
            RTCRtpTransceiverDirection,
        },
        description::{AddIceCandidateError, CreateDescriptionError, SetDescriptionError},
        observer::RTCPeerConnectionObserver,
        track::{
            AudioTrack, MediaStreamError, MediaStreamTrack, MediaStreamTrackSink,
            TrackSinkListener, VideoTrack,
        },
    },
    session::{
        MediaSessionSignaling, MediaSessionState, NegotiationError, NegotiationState, SessionInfo,
        SessionObserverBridge, Signal,
    },
};

/// Failure while creating or running a native receiver session.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ReceiverSessionError {
    /// WebRTC could not create or update the peer connection.
    #[error("peer connection failed: {0}")]
    Rtc(#[from] RTCError),
    /// WebRTC could not create a data channel.
    #[error("data channel failed: {0}")]
    DataChannel(#[from] DataChannelError),
    /// A media track operation failed.
    #[error("media track failed: {0}")]
    Track(#[from] MediaStreamError),
    /// WebRTC could not create an SDP offer.
    #[error("description creation failed: {0}")]
    CreateDescription(#[from] CreateDescriptionError),
    /// WebRTC rejected a local or remote description.
    #[error("description application failed: {0}")]
    SetDescription(#[from] SetDescriptionError),
    /// WebRTC rejected an ICE candidate.
    #[error("ICE candidate failed: {0}")]
    IceCandidate(#[from] AddIceCandidateError),
    /// Statistics could not be normalized.
    #[error("statistics failed: {0}")]
    Stats(#[from] ReceiverStatsError),
    /// No decoder is available for any requested codec.
    #[error("no requested video decoder is available")]
    DecoderUnavailable,
    /// The configured codec list is empty.
    #[error("at least one video codec must be enabled")]
    NoCodecs,
    /// A remote offer was supplied to a receiver acting as offerer.
    #[error("a receiver session cannot accept a remote offer after creating its transceivers")]
    UnexpectedOffer,
    /// A remote answer was already applied.
    #[error("a remote description is already active")]
    RemoteDescriptionAlreadySet,
    /// The remote SDP was empty.
    #[error("received an empty SDP")]
    EmptySdp,
}

impl From<NegotiationError> for ReceiverSessionError {
    fn from(error: NegotiationError) -> Self {
        match error {
            NegotiationError::SetDescription(error) => Self::SetDescription(error),
            NegotiationError::IceCandidate(error) => Self::IceCandidate(error),
        }
    }
}

/// Result type used by receiver session operations.
pub type ReceiverSessionResult<T> = StdResult<T, ReceiverSessionError>;

/// Configuration for one native receiver session.
#[derive(Clone, Debug)]
pub struct ReceiverSessionConfig {
    /// Whether to advertise an incoming audio section.
    pub audio_enabled: bool,
    /// Candidates gathered before the initial offer is applied locally.
    pub ice_candidate_pool_size: u8,
    /// Minimum WebRTC playout delay in milliseconds.
    pub minimum_playout_delay_ms: u32,
    /// Codecs the native decoder factory may advertise.
    pub codecs: Vec<VideoCodecId>,
    /// Whether to use FFmpeg software decoding when D3D11VA is unavailable.
    pub allow_software_decode: bool,
}

impl ReceiverSessionConfig {
    /// Creates a receiver configuration with all supported video codecs.
    pub fn new() -> Self {
        Self {
            audio_enabled: false,
            ice_candidate_pool_size: 4,
            minimum_playout_delay_ms: 0,
            codecs: vec![VideoCodecId::AVC, VideoCodecId::HEVC, VideoCodecId::AV1],
            allow_software_decode: true,
        }
    }
}

impl Default for ReceiverSessionConfig {
    fn default() -> Self {
        Self::new()
    }
}

type VideoHandler = dyn Fn(DecodedVideoFrame) + Send + Sync;
type AudioHandler = dyn Fn(AudioFrame) + Send + Sync;
type CursorHandler = dyn Fn(HostCursorState) + Send + Sync;

#[derive(Default)]
struct ReceiverHandlers {
    video: Vec<Arc<VideoHandler>>,
    audio: Vec<Arc<AudioHandler>>,
    playback: Option<Arc<AudioHandler>>,
    cursor: Vec<Arc<CursorHandler>>,
    host_cursor: Option<Arc<CursorHandler>>,
}

struct ReceiverShared {
    handlers: Mutex<ReceiverHandlers>,
    listeners: Mutex<Vec<TrackSinkListener>>,
    state: Mutex<MediaSessionState>,
}

impl ReceiverShared {
    fn new() -> Self {
        Self {
            handlers: Mutex::new(ReceiverHandlers::default()),
            listeners: Mutex::new(Vec::new()),
            state: Mutex::new(MediaSessionState::New),
        }
    }

    fn attach_video(self: &Arc<Self>, track: MediaStreamTrack<VideoTrack>) {
        let shared = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("nictus-video-sink".to_owned())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        tracing::error!(%error, "failed to create video sink runtime");
                        return;
                    }
                };

                let sink = VideoSink {
                    shared: Arc::clone(&shared),
                };
                match runtime.block_on(track.add_decoded_sink(sink)) {
                    Ok(listener) => shared.listeners.lock().push(listener),
                    Err(error) => {
                        tracing::warn!(%error, "failed to attach receiver video sink");
                    }
                }
            });
    }

    fn attach_audio(self: &Arc<Self>, track: MediaStreamTrack<AudioTrack>) {
        let shared = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("nictus-audio-sink".to_owned())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        tracing::error!(%error, "failed to create audio sink runtime");
                        return;
                    }
                };

                match runtime.block_on(track.add_sink(AudioSink {
                    shared: Arc::clone(&shared),
                })) {
                    Ok(listener) => shared.listeners.lock().push(listener),
                    Err(error) => {
                        tracing::warn!(%error, "failed to attach receiver audio sink");
                    }
                }
            });
    }
}

struct VideoSink {
    shared: Arc<ReceiverShared>,
}

impl MediaStreamTrackSink for VideoSink {
    type Frame = DecodedVideoFrame;

    fn sink(&self, frame: Self::Frame) -> bool {
        let handlers = self.shared.handlers.lock().video.clone();
        if handlers.is_empty() {
            return false;
        }

        for handler in handlers {
            handler(frame.clone());
        }

        true
    }
}

struct AudioSink {
    shared: Arc<ReceiverShared>,
}

impl MediaStreamTrackSink for AudioSink {
    type Frame = AudioFrame;

    fn sink(&self, frame: Self::Frame) -> bool {
        let (playback, handlers) = {
            let handlers = self.shared.handlers.lock();
            (handlers.playback.clone(), handlers.audio.clone())
        };
        if playback.is_none() && handlers.is_empty() {
            return false;
        }

        if let Some(playback) = playback {
            playback(frame.clone());
        }

        for handler in handlers {
            handler(frame.clone());
        }

        true
    }
}

struct CursorSink {
    shared: Arc<ReceiverShared>,
}

impl Sink for CursorSink {
    fn sink(&self, bytes: &[u8]) -> bool {
        let Ok(message) = HostCursorStateMessage::from_msgpack(bytes) else {
            return false;
        };

        let (host_cursor, handlers) = {
            let handlers = self.shared.handlers.lock();
            (handlers.host_cursor.clone(), handlers.cursor.clone())
        };

        if let Some(handler) = host_cursor {
            handler(message.cursor());
        }

        for handler in handlers {
            handler(message.cursor());
        }

        true
    }

    fn close(&self) {}
}

struct ReceiverObserver {
    shared: Arc<ReceiverShared>,
    signaling: SessionObserverBridge,
}

impl RTCPeerConnectionObserver for ReceiverObserver {
    fn on_connection_change(&self, state: crate::cxx::streamer::PeerConnectionState) {
        self.signaling.on_connection_change(state);
    }

    fn on_ice_candidate(&self, candidate: crate::rtc::description::RTCIceCandidate) {
        self.signaling.on_ice_candidate(candidate);
    }

    fn on_video_track(&self, track: MediaStreamTrack<VideoTrack>) {
        self.shared.attach_video(track);
    }

    fn on_audio_track(&self, track: MediaStreamTrack<AudioTrack>) {
        self.shared.attach_audio(track);
    }
}

/// One native WebRTC receiver session.
pub struct ReceiverSession {
    session: SessionInfo,
    peer: RTCPeerConnection,
    input_channel: Arc<RTCDataChannel>,
    _cursor_listener: SinkListener,
    shared: Arc<ReceiverShared>,
    stats: ReceiverStatsReader,
    signaling: Arc<dyn MediaSessionSignaling>,
    minimum_playout_delay_ms: u32,
    negotiation: NegotiationState,
}

impl ReceiverSession {
    /// Creates a receiver session and advertises video, optional audio, and the
    /// input data channel before negotiation starts.
    ///
    /// The application owns signaling. The returned session emits its offer
    /// through [`MediaSessionSignaling::on_signal`] when
    /// [`start`](Self::start) is called.
    ///
    /// ```no_run
    /// use std::sync::Arc;
    ///
    /// use nictus_core::{
    ///     codec::VideoCodecId,
    ///     receiver::{ReceiverSession, ReceiverSessionConfig},
    ///     session::{NoopMediaSessionSignaling, SessionInfo, VideoSettings},
    ///     rtc::VideoResolution,
    /// };
    ///
    /// async fn open() -> Result<(), Box<dyn std::error::Error>> {
    ///     let runtime = nictus_core::Runtime::new()?;
    ///     let nictus = runtime.create_nictus()?;
    ///     let session = SessionInfo {
    ///         id: "example".to_owned(),
    ///         settings: VideoSettings {
    ///             codec: VideoCodecId::AVC,
    ///             resolution: VideoResolution {
    ///                 width: 1920,
    ///                 height: 1080,
    ///             },
    ///             fps: 60,
    ///             bitrate_kbps: 12_000,
    ///         },
    ///         ice_servers: Vec::new(),
    ///     };
    ///     let mut receiver = ReceiverSession::new(
    ///         ReceiverSessionConfig::new(),
    ///         session,
    ///         NoopMediaSessionSignaling,
    ///         Arc::clone(nictus.graphics()),
    ///     )
    ///     .await?;
    ///     receiver.start().await?;
    ///     Ok(())
    /// }
    /// ```
    pub async fn new<H>(
        config: ReceiverSessionConfig,
        session: SessionInfo,
        signaling: H,
        graphics: Arc<Graphics>,
    ) -> ReceiverSessionResult<Self>
    where
        H: MediaSessionSignaling + 'static,
    {
        if config.codecs.is_empty() {
            return Err(ReceiverSessionError::NoCodecs);
        }

        let signaling: Arc<dyn MediaSessionSignaling> = Arc::new(signaling);
        let factory =
            NictusVideoDecoderFactory::new(graphics, config.codecs, config.allow_software_decode);
        if factory.is_empty() {
            return Err(ReceiverSessionError::DecoderUnavailable);
        }

        let rtc_config = RTCConfigurationBuilder::default()
            .set_ice_servers(session.ice_servers.clone())
            .set_ice_candidate_pool_size(config.ice_candidate_pool_size)
            .build();
        let shared = Arc::new(ReceiverShared::new());
        let observer_shared = Arc::clone(&shared);
        let observer = ReceiverObserver {
            shared: Arc::clone(&shared),
            signaling: SessionObserverBridge::new(
                Arc::from(session.id.as_str()),
                Arc::clone(&signaling),
                Some(Arc::new(move |state| {
                    *observer_shared.state.lock() = state;
                })),
            ),
        };
        let peer = RTCPeerConnection::new(
            &rtc_config,
            RTCVideoCodecFactories {
                encoder: None,
                decoder: Some(Box::new(factory)),
            },
            observer,
        )?;

        if !peer.add_transceiver(RTCMediaType::Video, RTCRtpTransceiverDirection::RecvOnly) {
            return Err(ReceiverSessionError::Rtc(RTCError::AddTransceiverFailed));
        }
        if config.audio_enabled
            && !peer.add_transceiver(RTCMediaType::Audio, RTCRtpTransceiverDirection::RecvOnly)
        {
            return Err(ReceiverSessionError::Rtc(RTCError::AddTransceiverFailed));
        }
        peer.set_jitter_buffer_minimum_delay(config.minimum_playout_delay_ms);

        let input_channel = Arc::new(
            peer.create_data_channel(
                INPUT_CHANNEL_LABEL,
                &crate::rtc::channel::RTCDataChannelOptionsBuilder::default().build(),
            )
            .await?,
        );
        let cursor_listener = input_channel.register_sink(CursorSink {
            shared: Arc::clone(&shared),
        });

        Ok(Self {
            session,
            input_channel,
            _cursor_listener: cursor_listener,
            shared,
            stats: ReceiverStatsReader::new(config.minimum_playout_delay_ms),
            signaling,
            minimum_playout_delay_ms: config.minimum_playout_delay_ms,
            peer,
            negotiation: NegotiationState::default(),
        })
    }

    /// Returns the immutable session metadata.
    pub fn session(&self) -> &SessionInfo {
        &self.session
    }

    /// Returns the current peer connection state.
    pub fn state(&self) -> MediaSessionState {
        *self.shared.state.lock()
    }

    /// Installs the decoded video callback. It runs on the video sink thread.
    ///
    /// ```no_run
    /// use nictus_core::{codec::DecodedVideoFrame, receiver::ReceiverSession};
    ///
    /// fn observe(session: &ReceiverSession) {
    ///     session.set_video_handler(|frame: DecodedVideoFrame| {
    ///         println!("{}x{}", frame.width, frame.height);
    ///     });
    /// }
    /// ```
    pub fn set_video_handler<F>(&self, handler: F)
    where
        F: Fn(DecodedVideoFrame) + Send + Sync + 'static,
    {
        self.shared.handlers.lock().video = vec![Arc::new(handler)];
    }

    /// Adds another decoded video callback without replacing existing ones.
    pub fn add_video_handler<F>(&self, handler: F)
    where
        F: Fn(DecodedVideoFrame) + Send + Sync + 'static,
    {
        self.shared.handlers.lock().video.push(Arc::new(handler));
    }

    /// Installs the decoded PCM callback. It runs on the audio sink thread.
    pub fn set_audio_handler<F>(&self, handler: F)
    where
        F: Fn(AudioFrame) + Send + Sync + 'static,
    {
        self.shared.handlers.lock().audio = vec![Arc::new(handler)];
    }

    /// Installs the host-cursor visibility callback.
    pub fn set_cursor_handler<F>(&self, handler: F)
    where
        F: Fn(HostCursorState) + Send + Sync + 'static,
    {
        self.shared.handlers.lock().cursor = vec![Arc::new(handler)];
    }

    pub fn set_audio_playback_handler<F>(&self, handler: F)
    where
        F: Fn(AudioFrame) + Send + Sync + 'static,
    {
        self.shared.handlers.lock().playback = Some(Arc::new(handler));
    }

    pub fn set_host_cursor_handler<F>(&self, handler: F)
    where
        F: Fn(HostCursorState) + Send + Sync + 'static,
    {
        self.shared.handlers.lock().host_cursor = Some(Arc::new(handler));
    }

    pub fn input_sender(&self) -> ReceiverInputSender {
        ReceiverInputSender::new(Arc::clone(&self.input_channel))
    }

    /// Starts negotiation by creating and publishing the local offer.
    pub async fn start(&mut self) -> ReceiverSessionResult<()> {
        let offer = self.peer.create_offer().await?;
        self.peer.set_local_description(offer.clone()).await?;
        self.signaling.on_signal(Signal::Offer(offer));
        Ok(())
    }

    /// Applies one remote answer or ICE candidate.
    pub async fn on_signal(&mut self, signal: Signal) -> ReceiverSessionResult<()> {
        match signal {
            Signal::Offer(_) => return Err(ReceiverSessionError::UnexpectedOffer),
            Signal::Answer(answer) => {
                if self.negotiation.remote_description_applied() {
                    return Err(ReceiverSessionError::RemoteDescriptionAlreadySet);
                }
                if answer.sdp.is_empty() {
                    return Err(ReceiverSessionError::EmptySdp);
                }
                self.negotiation
                    .set_remote_description(&self.peer, answer)
                    .await?;
            }
            Signal::IceCandidate(candidate) => {
                self.negotiation
                    .add_ice_candidate(&self.peer, candidate)
                    .await?;
            }
        }

        Ok(())
    }

    /// Sends one keyboard or mouse input message through the input channel.
    ///
    /// ```no_run
    /// use nictus_core::{
    ///     input::{InputMessage, Key, KeyState, VirtualKey},
    ///     receiver::ReceiverSession,
    /// };
    ///
    /// fn press(session: &ReceiverSession) {
    ///     let event = InputMessage::Keyboard(
    ///         Key::Virtual(VirtualKey::new(0x57)).event(KeyState::Down),
    ///     );
    ///     let _ = session.send_input(&event);
    /// }
    /// ```
    pub fn send_input(&self, message: &InputMessage) -> bool {
        if self.input_channel.get_state() != DataState::DataStateOpen {
            return false;
        }

        let Ok(payload) = message.to_msgpack() else {
            return false;
        };
        self.input_channel.send(&payload);
        true
    }

    /// Reads and normalizes a fresh WebRTC statistics snapshot.
    ///
    /// ```no_run
    /// use nictus_core::receiver::ReceiverSession;
    ///
    /// async fn print_stats(session: &ReceiverSession) -> Result<(), Box<dyn std::error::Error>> {
    ///     let stats = session.stats().await?;
    ///     println!("{} kbps, {} fps", stats.bitrate_kbps, stats.frames_per_second);
    ///     Ok(())
    /// }
    /// ```
    pub async fn stats(&self) -> ReceiverSessionResult<ReceiverStats> {
        let json = self.peer.get_stats().await?;
        let stats = if json.trim().is_empty() {
            self.stats.read("[]")?
        } else {
            self.stats.read(&json)?
        };
        Ok(stats)
    }

    /// Returns the current minimum playout delay.
    pub fn minimum_playout_delay_ms(&self) -> u32 {
        self.minimum_playout_delay_ms
    }
}

impl Drop for ReceiverSession {
    fn drop(&mut self) {
        self.shared.listeners.lock().clear();
        let mut handlers = self.shared.handlers.lock();
        handlers.video.clear();
        handlers.audio.clear();
        handlers.playback = None;
        handlers.cursor.clear();
        handlers.host_cursor = None;
    }
}
