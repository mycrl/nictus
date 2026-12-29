//! Pipe protocol values exchanged between the Agent and a bridged game.
//!
//! These declarations describe only the JSON wire contract. They intentionally
//! do not depend on `nictus-core`, so linking this crate cannot propagate
//! WebRTC, FFmpeg, or graphics libraries into a bridge-only artifact. The
//! Agent application is responsible for converting between these values and
//! Core's session and signaling types.
//!
//! ```
//! use nictus_agent_bridge::{
//!     MediaSessionConfig, SessionDescription, SessionDescriptionType, Signal, VideoCodec,
//!     VideoCodecId, VideoResolution, VideoStreamConfig,
//! };
//!
//! let signal = Signal::Offer(SessionDescription {
//!     kind: SessionDescriptionType::Offer,
//!     sdp: "v=0".to_owned(),
//! });
//! assert_eq!(
//!     serde_json::to_value(signal).unwrap(),
//!     serde_json::json!({"Offer": {"type": "offer", "sdp": "v=0"}}),
//! );
//!
//! let config = MediaSessionConfig {
//!     id: "session-123".to_owned(),
//!     video: VideoStreamConfig {
//!         codec: VideoCodecId::AVC,
//!         resolution: VideoResolution {
//!             width: 1920,
//!             height: 1080,
//!         },
//!         fps: 60,
//!         min_bitrate_kbps: 2_000,
//!         bitrate_kbps: 8_000,
//!         max_bitrate_kbps: 12_000,
//!     },
//!     active_offer: false,
//!     audio_enabled: true,
//!     ice_servers: Vec::new(),
//!     ice_candidate_pool_size: 4,
//!     pacer_burst_interval_ms: None,
//!     field_trials: None,
//!     encoder_implementation: Some(VideoCodec::Nvidia(VideoCodecId::AVC)),
//! };
//! let config = serde_json::to_value(config).unwrap();
//! assert_eq!(config["activeOffer"], false);
//! assert_eq!(config["video"]["minBitrateKbps"], 2_000);
//! assert_eq!(config["encoderImplementation"], serde_json::json!({"Nvidia": "avc"}));
//! ```

use serde::{Deserialize, Serialize};

/// Full configuration for one media session.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaSessionConfig {
    /// Opaque application session identifier.
    pub id: String,
    /// Selected video stream configuration.
    pub video: VideoStreamConfig,
    /// Whether this peer creates and sends the initial WebRTC offer.
    pub active_offer: bool,
    /// Whether to create and advertise an outgoing audio track.
    pub audio_enabled: bool,
    /// ICE servers supplied by the application.
    pub ice_servers: Vec<IceServer>,
    /// Number of ICE candidates gathered before a local description is set.
    pub ice_candidate_pool_size: u8,
    /// Pacer burst interval in milliseconds.
    pub pacer_burst_interval_ms: Option<u32>,
    /// WebRTC field trials applied when creating the peer connection.
    pub field_trials: Option<RTCFieldTrials>,
    /// Exact encoder implementation, or automatic selection when `None`.
    pub encoder_implementation: Option<VideoCodec>,
}

/// Selected video stream configuration for one session.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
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
    pub bitrate_kbps: u32,
    /// Maximum video bitrate in kilobits per second.
    pub max_bitrate_kbps: u32,
}

/// One supported output resolution.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub struct VideoResolution {
    /// Output width in pixels.
    pub width: u32,
    /// Output height in pixels.
    pub height: u32,
}

/// A video codec identity.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub enum VideoCodecId {
    /// AOMedia AV1.
    #[serde(rename = "av1")]
    AV1,
    /// ITU-T H.264/AVC.
    #[serde(rename = "avc")]
    AVC,
    /// ITU-T H.265/HEVC.
    #[serde(rename = "hevc")]
    HEVC,
}

/// One FFmpeg codec implementation and its hardware family.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub enum VideoCodec {
    /// NVIDIA NVENC implementation using D3D11 interop.
    Nvidia(VideoCodecId),
    /// Intel Quick Sync Video implementation.
    Qsv(VideoCodecId),
    /// Software H.264 fallback using FFmpeg's libx264.
    Fallback,
}

/// One STUN or TURN server used during ICE.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct IceServer {
    /// STUN or TURN URLs.
    pub urls: Vec<String>,
    /// Optional TURN username.
    pub username: Option<String>,
    /// Optional TURN credential.
    pub credential: Option<String>,
}

/// One custom WebRTC field trial.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RTCFieldTrial {
    /// Field trial name.
    pub name: String,
    /// Field trial value or parameter group.
    pub value: String,
}

/// Playout-delay RTP field trial values in milliseconds.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RTCPlayoutDelayFieldTrial {
    /// Minimum requested playout delay.
    pub min_ms: u32,
    /// Maximum requested playout delay.
    pub max_ms: u32,
}

/// Structured WebRTC field trials.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct RTCFieldTrials {
    /// Forces the sender playout-delay RTP header extension.
    pub force_send_playout_delay: Option<RTCPlayoutDelayFieldTrial>,
    /// Congestion-window queue limit in milliseconds.
    pub congestion_window_queue_size_ms: Option<u32>,
    /// Minimum bitrate used when congestion-window pushback begins.
    pub congestion_window_min_bitrate_bps: Option<u32>,
    /// Whether congestion-window pushback is limited to frame dropping.
    pub congestion_window_drop_frame: Option<bool>,
    /// Video pacer rate relative to the bandwidth estimate.
    pub pacing_factor: Option<f64>,
    /// Enables probing while the sender is application limited.
    pub alr_probing: Option<bool>,
    /// Controls draining of old packets when the pacer queue exceeds its limit.
    pub pacer_drain_queue: Option<bool>,
    /// Sends retransmissions outside normal pacer serialization.
    pub pacer_fast_retransmissions: Option<bool>,
    /// Enables faster recovery probing after a bandwidth drop.
    pub bwe_rapid_recovery_experiment: Option<bool>,
    /// Additional version-specific trials.
    pub custom: Vec<RTCFieldTrial>,
}

impl Default for RTCFieldTrials {
    fn default() -> Self {
        Self {
            force_send_playout_delay: None,
            congestion_window_queue_size_ms: Some(50),
            congestion_window_min_bitrate_bps: Some(300_000),
            congestion_window_drop_frame: Some(true),
            pacing_factor: Some(1.5),
            alr_probing: Some(true),
            pacer_drain_queue: Some(true),
            pacer_fast_retransmissions: Some(true),
            bwe_rapid_recovery_experiment: Some(true),
            custom: Vec::new(),
        }
    }
}

/// Which part of an offer/answer exchange a description represents.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionDescriptionType {
    /// Initial proposal sent from the caller to the callee.
    Offer,
    /// Provisional answer.
    #[serde(rename = "pranswer")]
    PrAnswer,
    /// Final answer that completes negotiation.
    Answer,
    /// Empty description that rolls the connection back.
    Rollback,
}

/// An SDP offer, provisional answer, answer, or rollback.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SessionDescription {
    /// Which part of the offer/answer exchange this description is.
    #[serde(rename = "type")]
    pub kind: SessionDescriptionType,
    /// Session description in SDP text form.
    pub sdp: String,
}

/// One ICE candidate or the end-of-candidates marker.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub struct IceCandidate {
    /// SDP `candidate` attribute.
    pub candidate: String,
    /// Identification tag of the media section.
    pub sdp_mid: String,
    /// Zero-based index of the media section in the SDP.
    pub sdp_mline_index: u8,
}

/// Signaling message emitted or accepted by a bridged media session.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Signal {
    /// Remote or local offer.
    Offer(SessionDescription),
    /// Remote or local answer.
    Answer(SessionDescription),
    /// Remote or local ICE candidate.
    IceCandidate(IceCandidate),
}

/// SDK lifecycle state independent of WebRTC-specific types.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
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
