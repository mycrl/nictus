//! Transport-neutral gateway protocol used by Nictus agents, the broker, and
//! consoles.
//!
//! Applications own the physical connection and implement the gateway byte
//! [`Transport`]. Gateway owns yamux multiplexing and adapts it to protorpc
//! internally.
//!
//! Protocol buffer types are private implementation details. Public APIs use
//! the Rust types in this module.

mod ffi;

#[cfg(not(target_arch = "wasm32"))]
pub mod agent;

#[cfg(not(target_arch = "wasm32"))]
pub mod broker;

pub mod transport;

pub use transport::{AgentTransport, GatewayConnection, Transport};

mod proto {
    #![allow(
        clippy::all,
        dead_code,
        missing_docs,
        non_camel_case_types,
        non_snake_case,
        non_upper_case_globals
    )]

    include!(concat!(env!("OUT_DIR"), "/nictus.gateway.rs"));
}

#[cfg(not(target_arch = "wasm32"))]
use std::pin::Pin;

use std::str::FromStr;

#[cfg(target_arch = "wasm32")]
pub use ffi::console::Gateway;

#[cfg(not(target_arch = "wasm32"))]
use futures_util::Stream;

pub use protorpc::async_trait;

use serde::{Deserialize, Serialize};

/// A video codec supported by the agent.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VideoCodec {
    /// ITU-T H.264.
    AVC,
    /// ITU-T H.265/HEVC.
    HEVC,
    /// AOMedia AV1.
    AV1,
}

impl FromStr for VideoCodec {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Ok(match value.trim().to_ascii_lowercase().as_str() {
            "av1" => Self::AV1,
            "avc" => Self::AVC,
            "hevc" => Self::HEVC,
            _ => return Err(format!("unsupport the video codec ${value}")),
        })
    }
}

impl From<VideoCodec> for proto::VideoCodec {
    fn from(codec: VideoCodec) -> Self {
        match codec {
            VideoCodec::AVC => Self::H264,
            VideoCodec::HEVC => Self::Hevc,
            VideoCodec::AV1 => Self::Av1,
        }
    }
}

impl TryFrom<proto::VideoCodec> for VideoCodec {
    type Error = String;

    fn try_from(codec: proto::VideoCodec) -> Result<Self, Self::Error> {
        match codec {
            proto::VideoCodec::H264 => Ok(Self::AVC),
            proto::VideoCodec::Hevc => Ok(Self::HEVC),
            proto::VideoCodec::Av1 => Ok(Self::AV1),
        }
    }
}

/// One encoded video resolution.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoResolution {
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
}

impl From<VideoResolution> for proto::VideoResolution {
    fn from(resolution: VideoResolution) -> Self {
        Self {
            width: resolution.width,
            height: resolution.height,
        }
    }
}

impl From<proto::VideoResolution> for VideoResolution {
    fn from(resolution: proto::VideoResolution) -> Self {
        Self {
            width: resolution.width,
            height: resolution.height,
        }
    }
}

/// Video settings selected for one session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoSettings {
    /// Codec used in both directions.
    pub codec: VideoCodec,
    /// Requested output resolution.
    pub resolution: VideoResolution,
    /// Maximum output frame rate.
    pub fps: u32,
    /// Maximum target bitrate in kilobits per second.
    pub bitrate_kbps: u32,
}

impl From<VideoSettings> for proto::VideoSettings {
    fn from(settings: VideoSettings) -> Self {
        Self {
            codec: proto::VideoCodec::from(settings.codec) as i32,
            resolution: Some(settings.resolution.into()),
            fps: settings.fps,
            bitrate_kbps: settings.bitrate_kbps,
        }
    }
}

impl TryFrom<proto::VideoSettings> for VideoSettings {
    type Error = String;

    fn try_from(settings: proto::VideoSettings) -> Result<Self, Self::Error> {
        let codec = proto::VideoCodec::try_from(settings.codec)
            .map_err(|_| format!("unknown video codec value {}", settings.codec))?;
        let resolution = settings
            .resolution
            .ok_or_else(|| "video resolution is missing".to_owned())?;

        Ok(Self {
            codec: codec.try_into()?,
            resolution: resolution.into(),
            fps: settings.fps,
            bitrate_kbps: settings.bitrate_kbps,
        })
    }
}

/// Video choices advertised by one agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoCapabilities {
    /// Codecs for which the agent has an encoder.
    pub codecs: Vec<VideoCodec>,
    /// Output resolutions accepted by the agent.
    pub resolutions: Vec<VideoResolution>,
    /// Output frame rates accepted by the agent.
    pub frame_rates: Vec<u32>,
}

impl From<VideoCapabilities> for proto::VideoCapabilities {
    fn from(capabilities: VideoCapabilities) -> Self {
        Self {
            codecs: capabilities
                .codecs
                .into_iter()
                .map(|codec| proto::VideoCodec::from(codec) as i32)
                .collect(),
            resolutions: capabilities
                .resolutions
                .into_iter()
                .map(Into::into)
                .collect(),
            frame_rates: capabilities.frame_rates,
        }
    }
}

impl TryFrom<proto::VideoCapabilities> for VideoCapabilities {
    type Error = String;

    fn try_from(capabilities: proto::VideoCapabilities) -> Result<Self, Self::Error> {
        Ok(Self {
            codecs: capabilities
                .codecs
                .into_iter()
                .map(|codec| {
                    proto::VideoCodec::try_from(codec)
                        .map_err(|_| format!("unknown video codec value {codec}"))
                        .and_then(VideoCodec::try_from)
                })
                .collect::<Result<_, _>>()?,
            resolutions: capabilities
                .resolutions
                .into_iter()
                .map(Into::into)
                .collect(),
            frame_rates: capabilities.frame_rates,
        })
    }
}

/// One STUN or TURN endpoint.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RTCIceServer {
    /// STUN or TURN URLs.
    pub urls: Vec<String>,
    /// TURN username.
    pub username: Option<String>,
    /// TURN credential.
    pub credential: Option<String>,
}

impl From<RTCIceServer> for proto::IceServer {
    fn from(server: RTCIceServer) -> Self {
        Self {
            urls: server.urls,
            username: server.username,
            credential: server.credential,
        }
    }
}

impl From<proto::IceServer> for RTCIceServer {
    fn from(server: proto::IceServer) -> Self {
        Self {
            urls: server.urls,
            username: server.username,
            credential: server.credential,
        }
    }
}

/// Which part of an offer/answer exchange an SDP description represents.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RTCSessionDescriptionType {
    /// Initial proposal.
    Offer,
    /// Provisional answer.
    #[serde(rename = "pranswer")]
    PrAnswer,
    /// Final answer.
    Answer,
    /// Rollback to the previous stable state.
    Rollback,
}

/// One SDP offer, answer, provisional answer, or rollback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RTCSessionDescription {
    /// Description kind.
    #[serde(rename = "type")]
    pub kind: RTCSessionDescriptionType,
    /// Session description text.
    pub sdp: String,
}

impl From<RTCSessionDescription> for proto::SdpDescription {
    fn from(description: RTCSessionDescription) -> Self {
        Self {
            kind: match description.kind {
                RTCSessionDescriptionType::Offer => "offer",
                RTCSessionDescriptionType::PrAnswer => "pranswer",
                RTCSessionDescriptionType::Answer => "answer",
                RTCSessionDescriptionType::Rollback => "rollback",
            }
            .to_owned(),
            sdp: description.sdp,
        }
    }
}

impl TryFrom<proto::SdpDescription> for RTCSessionDescription {
    type Error = String;

    fn try_from(description: proto::SdpDescription) -> Result<Self, Self::Error> {
        let kind = match description.kind.as_str() {
            "offer" => RTCSessionDescriptionType::Offer,
            "pranswer" => RTCSessionDescriptionType::PrAnswer,
            "answer" => RTCSessionDescriptionType::Answer,
            "rollback" => RTCSessionDescriptionType::Rollback,
            value => return Err(format!("unknown SDP description kind {value}")),
        };

        Ok(Self {
            kind,
            sdp: description.sdp,
        })
    }
}

/// One ICE candidate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RTCIceCandidate {
    /// SDP candidate attribute.
    pub candidate: String,
    /// Identification tag of the media section.
    pub sdp_mid: String,
    /// Zero-based media-section index.
    pub sdp_mline_index: u8,
}

impl From<RTCIceCandidate> for proto::IceCandidate {
    fn from(candidate: RTCIceCandidate) -> Self {
        Self {
            candidate: candidate.candidate,
            sdp_mid: candidate.sdp_mid,
            sdp_mline_index: u32::from(candidate.sdp_mline_index),
        }
    }
}

impl TryFrom<proto::IceCandidate> for RTCIceCandidate {
    type Error = String;

    fn try_from(candidate: proto::IceCandidate) -> Result<Self, Self::Error> {
        Ok(Self {
            candidate: candidate.candidate,
            sdp_mid: candidate.sdp_mid,
            sdp_mline_index: candidate
                .sdp_mline_index
                .try_into()
                .map_err(|_| "ICE media-section index exceeds 255".to_owned())?,
        })
    }
}

/// One WebRTC signaling payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum Signal {
    /// Session offer.
    Offer(RTCSessionDescription),
    /// Session answer.
    Answer(RTCSessionDescription),
    /// Trickled ICE candidate.
    IceCandidate(RTCIceCandidate),
}

impl From<Signal> for proto::Signal {
    fn from(signal: Signal) -> Self {
        let signal = match signal {
            Signal::Offer(description) => proto::signal::Signal::Offer(description.into()),
            Signal::Answer(description) => proto::signal::Signal::Answer(description.into()),
            Signal::IceCandidate(candidate) => {
                proto::signal::Signal::IceCandidate(candidate.into())
            }
        };

        Self {
            signal: Some(signal),
        }
    }
}

impl TryFrom<proto::Signal> for Signal {
    type Error = String;

    fn try_from(signal: proto::Signal) -> Result<Self, Self::Error> {
        match signal
            .signal
            .ok_or_else(|| "signal payload is missing".to_owned())?
        {
            proto::signal::Signal::Offer(description) => Ok(Self::Offer(description.try_into()?)),
            proto::signal::Signal::Answer(description) => Ok(Self::Answer(description.try_into()?)),
            proto::signal::Signal::IceCandidate(candidate) => {
                Ok(Self::IceCandidate(candidate.try_into()?))
            }
        }
    }
}

/// Public information about one connected agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Agent {
    /// Stable agent identifier.
    pub id: String,
    /// Human-readable agent name.
    pub name: String,
    /// Agent media capabilities.
    pub capabilities: VideoCapabilities,
}

impl From<Agent> for proto::Agent {
    fn from(agent: Agent) -> Self {
        Self {
            id: agent.id,
            name: agent.name,
            capabilities: Some(agent.capabilities.into()),
        }
    }
}

impl TryFrom<proto::Agent> for Agent {
    type Error = String;

    fn try_from(agent: proto::Agent) -> Result<Self, Self::Error> {
        let capabilities = agent
            .capabilities
            .ok_or_else(|| "agent capabilities are missing".to_owned())?;

        Ok(Self {
            id: agent.id,
            name: agent.name,
            capabilities: capabilities.try_into()?,
        })
    }
}

/// One cached console preview image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    /// JPEG image bytes.
    pub jpeg: Vec<u8>,
    /// Monotonic revision assigned by the gateway.
    pub revision: u64,
}

impl From<Snapshot> for proto::Snapshot {
    fn from(snapshot: Snapshot) -> Self {
        Self {
            jpeg: snapshot.jpeg,
            revision: snapshot.revision,
        }
    }
}

impl TryFrom<proto::Snapshot> for Snapshot {
    type Error = String;

    fn try_from(snapshot: proto::Snapshot) -> Result<Self, Self::Error> {
        if snapshot.jpeg.is_empty() {
            return Err("snapshot image is empty".to_owned());
        }

        Ok(Self {
            jpeg: snapshot.jpeg,
            revision: snapshot.revision,
        })
    }
}

/// Broker-created immutable session metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    /// Stable session identifier.
    pub id: String,
    /// Connected agent identifier.
    pub agent: String,
    /// Console-selected settings.
    pub settings: VideoSettings,
    /// ICE servers shared by both peers.
    pub ice_servers: Vec<RTCIceServer>,
}

/// Public session metadata exposed to console occupancy discovery.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    /// Stable session identifier.
    pub id: String,
    /// Connected agent identifier.
    pub agent: String,
    /// Console-selected settings.
    pub settings: VideoSettings,
}

impl From<&Session> for SessionInfo {
    fn from(session: &Session) -> Self {
        Self {
            id: session.id.clone(),
            agent: session.agent.clone(),
            settings: session.settings.clone(),
        }
    }
}

impl From<SessionInfo> for proto::SessionInfo {
    fn from(session: SessionInfo) -> Self {
        Self {
            id: session.id,
            agent: session.agent,
            settings: Some(session.settings.into()),
        }
    }
}

impl TryFrom<proto::SessionInfo> for SessionInfo {
    type Error = String;

    fn try_from(session: proto::SessionInfo) -> Result<Self, Self::Error> {
        let settings = session
            .settings
            .ok_or_else(|| "session video settings are missing".to_owned())?;

        Ok(Self {
            id: session.id,
            agent: session.agent,
            settings: settings.try_into()?,
        })
    }
}

impl From<Session> for proto::SessionBrokerMessage {
    fn from(session: Session) -> Self {
        Self {
            message: Some(proto::session_broker_message::Message::Opened(
                session.into(),
            )),
        }
    }
}

impl From<Signal> for proto::SessionBrokerMessage {
    fn from(signal: Signal) -> Self {
        Self {
            message: Some(proto::session_broker_message::Message::Signal(
                signal.into(),
            )),
        }
    }
}

impl From<Session> for proto::Session {
    fn from(session: Session) -> Self {
        Self {
            id: session.id,
            agent: session.agent,
            settings: Some(session.settings.into()),
            ice_servers: session.ice_servers.into_iter().map(Into::into).collect(),
        }
    }
}

impl TryFrom<proto::Session> for Session {
    type Error = String;

    fn try_from(session: proto::Session) -> Result<Self, Self::Error> {
        let settings = session
            .settings
            .ok_or_else(|| "session video settings are missing".to_owned())?;

        Ok(Self {
            id: session.id,
            agent: session.agent,
            settings: settings.try_into()?,
            ice_servers: session.ice_servers.into_iter().map(Into::into).collect(),
        })
    }
}

/// Parameters used by a console to open one session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionParams {
    /// Target agent identifier.
    pub agent: String,
    /// Requested media settings.
    pub settings: VideoSettings,
}

pub(crate) enum ConsoleSessionMessage {
    Open(SessionParams),
    Signal(Signal),
}

impl From<ConsoleSessionMessage> for proto::ConsoleSessionMessage {
    fn from(message: ConsoleSessionMessage) -> Self {
        let message = match message {
            ConsoleSessionMessage::Open(params) => {
                proto::console_session_message::Message::Open(params.into())
            }
            ConsoleSessionMessage::Signal(signal) => {
                proto::console_session_message::Message::Signal(signal.into())
            }
        };

        Self {
            message: Some(message),
        }
    }
}

impl TryFrom<proto::ConsoleSessionMessage> for ConsoleSessionMessage {
    type Error = String;

    fn try_from(message: proto::ConsoleSessionMessage) -> Result<Self, Self::Error> {
        match message
            .message
            .ok_or_else(|| "console session payload is missing".to_owned())?
        {
            proto::console_session_message::Message::Open(params) => {
                Ok(Self::Open(params.try_into()?))
            }
            proto::console_session_message::Message::Signal(signal) => {
                Ok(Self::Signal(signal.try_into()?))
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) enum AgentSessionMessage {
    Open(Session),
    Signal(Signal),
}

impl From<SessionParams> for proto::SessionParams {
    fn from(params: SessionParams) -> Self {
        Self {
            agent: params.agent,
            settings: Some(params.settings.into()),
        }
    }
}

impl TryFrom<proto::SessionParams> for SessionParams {
    type Error = String;

    fn try_from(params: proto::SessionParams) -> Result<Self, Self::Error> {
        let settings = params
            .settings
            .ok_or_else(|| "session video settings are missing".to_owned())?;

        Ok(Self {
            agent: params.agent,
            settings: settings.try_into()?,
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl From<AgentSessionMessage> for proto::AgentSessionMessage {
    fn from(message: AgentSessionMessage) -> Self {
        let message = match message {
            AgentSessionMessage::Open(session) => {
                proto::agent_session_message::Message::Open(session.into())
            }
            AgentSessionMessage::Signal(signal) => {
                proto::agent_session_message::Message::Signal(signal.into())
            }
        };

        Self {
            message: Some(message),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl TryFrom<proto::AgentSessionMessage> for AgentSessionMessage {
    type Error = String;

    fn try_from(message: proto::AgentSessionMessage) -> Result<Self, Self::Error> {
        match message
            .message
            .ok_or_else(|| "agent session payload is missing".to_owned())?
        {
            proto::agent_session_message::Message::Open(session) => {
                Ok(Self::Open(session.try_into()?))
            }
            proto::agent_session_message::Message::Signal(signal) => {
                Ok(Self::Signal(signal.try_into()?))
            }
        }
    }
}

pub(crate) enum SessionBrokerMessage {
    #[allow(dead_code)]
    Opened(Session),
    Signal(Signal),
}

impl TryFrom<proto::SessionBrokerMessage> for SessionBrokerMessage {
    type Error = String;

    fn try_from(message: proto::SessionBrokerMessage) -> Result<Self, Self::Error> {
        match message
            .message
            .ok_or_else(|| "session response payload is missing".to_owned())?
        {
            proto::session_broker_message::Message::Opened(session) => {
                Ok(Self::Opened(session.try_into()?))
            }
            proto::session_broker_message::Message::Signal(signal) => {
                Ok(Self::Signal(signal.try_into()?))
            }
        }
    }
}

/// Console agent-discovery event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AgentEvent {
    /// Complete agent snapshot.
    AgentList {
        /// Current online agents.
        agents: Vec<Agent>,
    },
    /// An agent became available.
    AgentOnline {
        /// Newly available agent.
        agent: Agent,
    },
    /// An agent changed its public capabilities.
    AgentUpdated {
        /// Updated agent.
        agent: Agent,
    },
    /// An agent left discovery.
    AgentOffline {
        /// Offline agent identifier.
        agent: String,
        /// Why the agent left discovery.
        reason: AgentOfflineReason,
    },
    /// An agent uploaded a new preview snapshot.
    SnapshotUpdated {
        /// Agent identifier.
        agent: String,
        /// Monotonic snapshot revision.
        revision: u64,
    },
}

impl From<AgentEvent> for proto::AgentEvent {
    fn from(event: AgentEvent) -> Self {
        let event = match event {
            AgentEvent::AgentList { agents } => {
                proto::agent_event::Event::AgentList(proto::AgentList {
                    agents: agents.into_iter().map(Into::into).collect(),
                })
            }
            AgentEvent::AgentOnline { agent } => {
                proto::agent_event::Event::AgentOnline(agent.into())
            }
            AgentEvent::AgentUpdated { agent } => {
                proto::agent_event::Event::AgentUpdated(agent.into())
            }
            AgentEvent::AgentOffline { agent, reason } => {
                proto::agent_event::Event::AgentOffline(proto::AgentOffline {
                    agent,
                    reason: match reason {
                        AgentOfflineReason::Disconnected => "disconnected",
                        AgentOfflineReason::HeartbeatTimeout => "heartbeatTimeout",
                    }
                    .to_owned(),
                })
            }
            AgentEvent::SnapshotUpdated { agent, revision } => {
                proto::agent_event::Event::SnapshotUpdated(proto::SnapshotUpdated {
                    agent,
                    revision,
                })
            }
        };

        Self { event: Some(event) }
    }
}

impl TryFrom<proto::AgentEvent> for AgentEvent {
    type Error = String;

    fn try_from(event: proto::AgentEvent) -> Result<Self, Self::Error> {
        match event
            .event
            .ok_or_else(|| "agent event payload is missing".to_owned())?
        {
            proto::agent_event::Event::AgentList(list) => Ok(Self::AgentList {
                agents: list
                    .agents
                    .into_iter()
                    .map(Agent::try_from)
                    .collect::<Result<_, _>>()?,
            }),
            proto::agent_event::Event::AgentOnline(agent) => Ok(Self::AgentOnline {
                agent: agent.try_into()?,
            }),
            proto::agent_event::Event::AgentUpdated(agent) => Ok(Self::AgentUpdated {
                agent: agent.try_into()?,
            }),
            proto::agent_event::Event::AgentOffline(agent) => Ok(Self::AgentOffline {
                agent: agent.agent,
                reason: match agent.reason.as_str() {
                    "heartbeatTimeout" => AgentOfflineReason::HeartbeatTimeout,
                    _ => AgentOfflineReason::Disconnected,
                },
            }),
            proto::agent_event::Event::SnapshotUpdated(snapshot) => Ok(Self::SnapshotUpdated {
                agent: snapshot.agent,
                revision: snapshot.revision,
            }),
        }
    }
}

/// Reason an agent left console discovery.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentOfflineReason {
    /// The agent connection closed.
    Disconnected,
    /// The broker stopped receiving heartbeats.
    HeartbeatTimeout,
}

/// Error returned by a gateway operation or session stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayFault {
    /// Human-readable failure reason.
    pub message: String,
}

impl GatewayFault {
    /// Creates one operation failure.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for GatewayFault {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for GatewayFault {}

/// Boxed signals written into a session.
///
/// Closing this stream closes the associated session.
#[cfg(not(target_arch = "wasm32"))]
pub type SignalInput = Pin<Box<dyn Stream<Item = Signal> + Send + 'static>>;

/// Boxed signals read from a session.
#[cfg(not(target_arch = "wasm32"))]
pub type SignalOutput = Pin<Box<dyn Stream<Item = Result<Signal, GatewayFault>> + Send + 'static>>;

/// Output future returned by an agent [`SessionHandler`].
#[cfg(not(target_arch = "wasm32"))]
pub type SessionFuture =
    Pin<Box<dyn std::future::Future<Output = Result<SignalOutput, GatewayFault>> + Send + 'static>>;

/// Agent-side handler for one bidirectional session stream.
///
/// The handler owns the console signal stream and returns the signals produced
/// by WebRTC. Ending either stream closes the session.
///
/// ```no_run
/// use futures_util::stream;
/// use nictus_gateway::{Session, SessionFuture, SessionHandler, SignalInput};
///
/// struct Handler;
///
/// impl SessionHandler for Handler {
///     fn on_session(&self, _session: Session, _input: SignalInput) -> SessionFuture {
///         Box::pin(async { Ok(Box::pin(stream::empty()) as nictus_gateway::SignalOutput) })
///     }
/// }
/// ```
#[cfg(not(target_arch = "wasm32"))]
pub trait SessionHandler: Send + Sync + 'static {
    /// Starts one session and returns its output signal stream.
    fn on_session(&self, session: Session, input: SignalInput) -> SessionFuture;
}
