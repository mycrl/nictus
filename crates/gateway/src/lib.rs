//! Transport-neutral gateway protocol used by Nictus agents, the broker, and
//! consoles.
//!
//! Applications own the physical connection and implement the gateway byte
//! [`Transport`]. Gateway owns yamux multiplexing and adapts it to protorpc
//! internally. Protocol buffer types stay private; public APIs use the Rust
//! types in this module.

#![warn(missing_docs)]

#[cfg(not(target_arch = "wasm32"))]
pub mod agent;

#[cfg(not(target_arch = "wasm32"))]
pub mod broker;

pub mod transport;

#[cfg(target_arch = "wasm32")]
mod webassembly;

pub use protorpc::async_trait;
pub use transport::{Endpoint, Transport, YamuxTransport};

#[cfg(target_arch = "wasm32")]
pub use webassembly::Gateway;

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
    pub type Empty = ();
}

use std::collections::HashMap;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
#[cfg(not(target_arch = "wasm32"))]
use tokio::sync::mpsc::UnboundedReceiver;

const SESSION_REQUEST_HEADER: &str = "x-nictus-session-request";
const SESSION_RESPONSE_HEADER: &str = "x-nictus-session-response";

/// A video codec supported by a capture source.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VideoCodec {
    /// ITU-T H.264 / AVC.
    AVC,
    /// ITU-T H.265 / HEVC.
    HEVC,
    /// AOMedia AV1.
    AV1,
}

impl From<VideoCodec> for proto::CodecType {
    fn from(codec: VideoCodec) -> Self {
        match codec {
            VideoCodec::AVC => Self::Avc,
            VideoCodec::HEVC => Self::Hevc,
            VideoCodec::AV1 => Self::Av1,
        }
    }
}

impl TryFrom<proto::CodecType> for VideoCodec {
    type Error = String;

    fn try_from(codec: proto::CodecType) -> Result<Self, Self::Error> {
        match codec {
            proto::CodecType::Unspecified => Err("video codec is unspecified".to_owned()),
            proto::CodecType::Avc => Ok(Self::AVC),
            proto::CodecType::Hevc => Ok(Self::HEVC),
            proto::CodecType::Av1 => Ok(Self::AV1),
        }
    }
}

/// Video frame dimensions.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoResolution {
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
}

impl From<VideoResolution> for proto::Resolution {
    fn from(resolution: VideoResolution) -> Self {
        Self {
            width: resolution.width,
            height: resolution.height,
        }
    }
}

impl TryFrom<proto::Resolution> for VideoResolution {
    type Error = String;

    fn try_from(resolution: proto::Resolution) -> Result<Self, Self::Error> {
        if resolution.width == 0 || resolution.height == 0 {
            return Err("video resolution dimensions must be positive".to_owned());
        }

        Ok(Self {
            width: resolution.width,
            height: resolution.height,
        })
    }
}

/// Capture and encoding choices advertised by one source.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    /// Supported video codecs.
    pub codecs: Vec<VideoCodec>,
    /// Supported frame resolutions.
    pub resolutions: Vec<VideoResolution>,
    /// Supported frame rates in frames per second.
    pub frame_rates: Vec<u32>,
    /// Supported target bitrates in kilobits per second.
    pub bitrate_kbps: Vec<u32>,
}

impl From<Capabilities> for proto::Capabilities {
    fn from(capabilities: Capabilities) -> Self {
        Self {
            codecs: capabilities
                .codecs
                .into_iter()
                .map(|codec| proto::CodecType::from(codec) as i32)
                .collect(),
            resolutions: capabilities
                .resolutions
                .into_iter()
                .map(Into::into)
                .collect(),
            frame_rates: capabilities.frame_rates,
            bitrate_kbps: capabilities.bitrate_kbps,
        }
    }
}

impl TryFrom<proto::Capabilities> for Capabilities {
    type Error = String;

    fn try_from(capabilities: proto::Capabilities) -> Result<Self, Self::Error> {
        Ok(Self {
            codecs: capabilities
                .codecs
                .into_iter()
                .map(|value| {
                    proto::CodecType::try_from(value)
                        .map_err(|_| format!("unknown video codec value {value}"))?
                        .try_into()
                })
                .collect::<Result<_, _>>()?,
            resolutions: capabilities
                .resolutions
                .into_iter()
                .map(TryInto::try_into)
                .collect::<Result<_, _>>()?,
            frame_rates: capabilities.frame_rates,
            bitrate_kbps: capabilities.bitrate_kbps,
        })
    }
}

/// Capture source category.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceType {
    /// Display or desktop capture.
    Monitor,
    /// Game window or process capture.
    Game,
}

impl From<SourceType> for proto::SourceType {
    fn from(source_type: SourceType) -> Self {
        match source_type {
            SourceType::Monitor => Self::Monitor,
            SourceType::Game => Self::Game,
        }
    }
}

impl TryFrom<proto::SourceType> for SourceType {
    type Error = String;

    fn try_from(source_type: proto::SourceType) -> Result<Self, Self::Error> {
        match source_type {
            proto::SourceType::Unspecified => Err("source type is unspecified".to_owned()),
            proto::SourceType::Monitor => Ok(Self::Monitor),
            proto::SourceType::Game => Ok(Self::Game),
        }
    }
}

/// One streamable capture source exposed by an agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    /// Stable source identifier unique within the agent.
    pub id: String,
    /// Human-readable source name.
    pub name: String,
    /// Capture source category.
    #[serde(rename = "type")]
    pub kind: SourceType,
    /// Capture and encoding choices supported by this source.
    pub capabilities: Capabilities,
}

impl From<Source> for proto::Source {
    fn from(source: Source) -> Self {
        Self {
            id: source.id,
            name: source.name,
            r#type: proto::SourceType::from(source.kind) as i32,
            capabilities: Some(source.capabilities.into()),
        }
    }
}

impl TryFrom<proto::Source> for Source {
    type Error = String;

    fn try_from(source: proto::Source) -> Result<Self, Self::Error> {
        if source.id.trim().is_empty() {
            return Err("source identifier must not be empty".to_owned());
        }

        if source.name.trim().is_empty() {
            return Err("source name must not be empty".to_owned());
        }

        Ok(Self {
            id: source.id,
            name: source.name,
            kind: proto::SourceType::try_from(source.r#type)
                .map_err(|_| format!("unknown source type value {}", source.r#type))?
                .try_into()?,
            capabilities: source
                .capabilities
                .ok_or_else(|| "source capabilities are missing".to_owned())?
                .try_into()?,
        })
    }
}

/// A registered agent node.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Agent {
    /// Agent-generated unique identifier.
    pub id: String,
    /// Human-readable agent name.
    pub name: String,
    /// Available capture sources.
    pub sources: Vec<Source>,
}

impl From<Agent> for proto::Agent {
    fn from(agent: Agent) -> Self {
        Self {
            id: agent.id,
            name: agent.name,
            sources: agent.sources.into_iter().map(Into::into).collect(),
        }
    }
}

impl TryFrom<proto::Agent> for Agent {
    type Error = String;

    fn try_from(agent: proto::Agent) -> Result<Self, Self::Error> {
        if agent.id.trim().is_empty() {
            return Err("agent identifier must not be empty".to_owned());
        }

        if agent.name.trim().is_empty() {
            return Err("agent name must not be empty".to_owned());
        }

        let mut sources = Vec::with_capacity(agent.sources.len());

        for source in agent.sources {
            let source = Source::try_from(source)?;

            if sources.iter().any(|item: &Source| item.id == source.id) {
                return Err(format!("duplicate source identifier `{}`", source.id));
            }

            sources.push(source);
        }

        Ok(Self {
            id: agent.id,
            name: agent.name,
            sources,
        })
    }
}

/// Host operating-system or session state.
#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SystemStatus {
    /// Unknown or unspecified state.
    #[default]
    Unspecified,
    /// Online and actively interactive.
    Active,
    /// Logged in with no input for an extended period.
    Idle,
    /// Screen locked.
    Locked,
    /// Current user session became inactive.
    UserSwitched,
    /// Suspended to RAM.
    Sleeping,
    /// Suspended to disk.
    Hibernating,
    /// System is shutting down.
    ShuttingDown,
}

impl From<SystemStatus> for proto::SystemStatusCode {
    fn from(status: SystemStatus) -> Self {
        match status {
            SystemStatus::Unspecified => Self::Unspecified,
            SystemStatus::Active => Self::Active,
            SystemStatus::Idle => Self::Idle,
            SystemStatus::Locked => Self::Locked,
            SystemStatus::UserSwitched => Self::UserSwitched,
            SystemStatus::Sleeping => Self::Sleeping,
            SystemStatus::Hibernating => Self::Hibernating,
            SystemStatus::ShuttingDown => Self::ShuttingDown,
        }
    }
}

impl TryFrom<proto::SystemStatusCode> for SystemStatus {
    type Error = String;

    fn try_from(status: proto::SystemStatusCode) -> Result<Self, Self::Error> {
        Ok(match status {
            proto::SystemStatusCode::Unspecified => Self::Unspecified,
            proto::SystemStatusCode::Active => Self::Active,
            proto::SystemStatusCode::Idle => Self::Idle,
            proto::SystemStatusCode::Locked => Self::Locked,
            proto::SystemStatusCode::UserSwitched => Self::UserSwitched,
            proto::SystemStatusCode::Sleeping => Self::Sleeping,
            proto::SystemStatusCode::Hibernating => Self::Hibernating,
            proto::SystemStatusCode::ShuttingDown => Self::ShuttingDown,
        })
    }
}

/// Broker-assigned Agent session status.
#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentStatusCode {
    /// Session status is unknown.
    #[default]
    Unspecified,
    /// The Agent has no assigned session and may accept one.
    Available,
    /// The Agent currently owns an active session.
    Occupied,
}

impl From<AgentStatusCode> for proto::AgentStatusCode {
    fn from(status: AgentStatusCode) -> Self {
        match status {
            AgentStatusCode::Unspecified => Self::Unspecified,
            AgentStatusCode::Available => Self::Available,
            AgentStatusCode::Occupied => Self::Occupied,
        }
    }
}

impl TryFrom<proto::AgentStatusCode> for AgentStatusCode {
    type Error = String;

    fn try_from(status: proto::AgentStatusCode) -> Result<Self, Self::Error> {
        Ok(match status {
            proto::AgentStatusCode::Unspecified => Self::Unspecified,
            proto::AgentStatusCode::Available => Self::Available,
            proto::AgentStatusCode::Occupied => Self::Occupied,
        })
    }
}

/// Point-in-time agent runtime state.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentState {
    /// Host operating-system state.
    pub system_status: SystemStatus,
    /// Session status assigned by the Broker.
    pub status_code: AgentStatusCode,
}

impl From<AgentState> for proto::AgentState {
    fn from(state: AgentState) -> Self {
        Self {
            system_state_code: proto::SystemStatusCode::from(state.system_status) as i32,
            status_code: proto::AgentStatusCode::from(state.status_code) as i32,
        }
    }
}

impl TryFrom<proto::AgentState> for AgentState {
    type Error = String;

    fn try_from(state: proto::AgentState) -> Result<Self, Self::Error> {
        Ok(Self {
            system_status: proto::SystemStatusCode::try_from(state.system_state_code)
                .map_err(|_| format!("unknown system status value {}", state.system_state_code))?
                .try_into()?,
            status_code: proto::AgentStatusCode::try_from(state.status_code)
                .map_err(|_| format!("unknown agent status value {}", state.status_code))?
                .try_into()?,
        })
    }
}

/// Agent state update delivered to consoles.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentEvent {
    /// Identifier of the agent whose state changed.
    pub agent_id: String,
    /// Updated state snapshot.
    pub state: AgentState,
}

impl From<AgentEvent> for proto::AgentEvent {
    fn from(event: AgentEvent) -> Self {
        Self {
            id: event.agent_id,
            state: Some(event.state.into()),
        }
    }
}

impl TryFrom<proto::AgentEvent> for AgentEvent {
    type Error = String;

    fn try_from(event: proto::AgentEvent) -> Result<Self, Self::Error> {
        Ok(Self {
            agent_id: event.id,
            state: event
                .state
                .ok_or_else(|| "agent event state is missing".to_owned())?
                .try_into()?,
        })
    }
}

/// One STUN or TURN endpoint.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RTCIceServer {
    /// STUN or TURN URLs.
    pub urls: Vec<String>,
    /// Optional TURN username.
    pub username: Option<String>,
    /// Optional TURN credential.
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

impl RTCSessionDescriptionType {
    fn from_browser_kind(kind: &str) -> Result<Self, String> {
        match kind {
            "offer" => Ok(Self::Offer),
            "pranswer" => Ok(Self::PrAnswer),
            "answer" => Ok(Self::Answer),
            "rollback" => Ok(Self::Rollback),
            _ => Err(format!("unknown SDP description kind `{kind}`")),
        }
    }

    fn browser_kind(self) -> &'static str {
        match self {
            Self::Offer => "offer",
            Self::PrAnswer => "pranswer",
            Self::Answer => "answer",
            Self::Rollback => "rollback",
        }
    }
}

/// One SDP offer, answer, provisional answer, or rollback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RTCSessionDescription {
    /// Browser-compatible SDP description type.
    #[serde(rename = "type")]
    pub kind: RTCSessionDescriptionType,
    /// Complete SDP payload.
    pub sdp: String,
}

impl From<RTCSessionDescription> for proto::SdpDescription {
    fn from(description: RTCSessionDescription) -> Self {
        Self {
            kind: description.kind.browser_kind().to_owned(),
            sdp: description.sdp,
        }
    }
}

impl TryFrom<proto::SdpDescription> for RTCSessionDescription {
    type Error = String;

    fn try_from(description: proto::SdpDescription) -> Result<Self, Self::Error> {
        Ok(Self {
            kind: RTCSessionDescriptionType::from_browser_kind(&description.kind)?,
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
    pub sdp_mid: Option<String>,
    /// Zero-based media-section index.
    pub sdp_mline_index: Option<u8>,
}

impl From<RTCIceCandidate> for proto::IceCandidate {
    fn from(candidate: RTCIceCandidate) -> Self {
        Self {
            candidate: candidate.candidate,
            sdp_mid: candidate.sdp_mid,
            sdp_mline_index: candidate.sdp_mline_index.map(u32::from),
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
                .map(|index| {
                    index
                        .try_into()
                        .map_err(|_| "ICE media-section index exceeds 255".to_owned())
                })
                .transpose()?,
        })
    }
}

/// One event exchanged inside a session signaling stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum SessionEvent {
    /// SDP offer.
    Offer(RTCSessionDescription),
    /// SDP answer.
    Answer(RTCSessionDescription),
    /// Trickled ICE candidate.
    IceCandidate(RTCIceCandidate),
}

/// Compatibility name for a session signaling event.
pub type Signal = SessionEvent;

impl From<SessionEvent> for proto::SessionEvent {
    fn from(event: SessionEvent) -> Self {
        let signal = match event {
            SessionEvent::Offer(description) => {
                proto::session_event::Signal::Offer(description.into())
            }
            SessionEvent::Answer(description) => {
                proto::session_event::Signal::Answer(description.into())
            }
            SessionEvent::IceCandidate(candidate) => {
                proto::session_event::Signal::IceCandidate(candidate.into())
            }
        };

        Self {
            signal: Some(signal),
        }
    }
}

impl TryFrom<proto::SessionEvent> for SessionEvent {
    type Error = String;

    fn try_from(event: proto::SessionEvent) -> Result<Self, Self::Error> {
        match event
            .signal
            .ok_or_else(|| "session event payload is missing".to_owned())?
        {
            proto::session_event::Signal::Offer(description) => {
                Ok(Self::Offer(description.try_into()?))
            }
            proto::session_event::Signal::Answer(description) => {
                Ok(Self::Answer(description.try_into()?))
            }
            proto::session_event::Signal::IceCandidate(candidate) => {
                Ok(Self::IceCandidate(candidate.try_into()?))
            }
        }
    }
}

/// Settings selected when opening one session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionParams {
    /// Agent that should own the session.
    pub agent_id: String,
    /// Selected capture source identifier.
    pub source_id: String,
    /// Selected video codec.
    pub codec: VideoCodec,
    /// Selected video resolution.
    pub resolution: VideoResolution,
    /// Selected target frame rate in frames per second.
    pub frame_rate: u32,
    /// Minimum encoder bitrate in kilobits per second.
    pub min_bitrate_kbps: u32,
    /// Selected target bitrate in kilobits per second.
    pub bitrate_kbps: u32,
    /// Maximum encoder bitrate in kilobits per second.
    pub max_bitrate_kbps: u32,
}

impl TryFrom<proto::OpenSessionRequest> for SessionParams {
    type Error = String;

    fn try_from(request: proto::OpenSessionRequest) -> Result<Self, Self::Error> {
        if request.agent_id.trim().is_empty() {
            return Err("agent identifier must not be empty".to_owned());
        }

        if request.source_id.trim().is_empty() {
            return Err("source identifier must not be empty".to_owned());
        }

        if request.frame_rate == 0 {
            return Err("frame rate must be positive".to_owned());
        }

        if request.min_bitrate_kbps == 0
            || request.bitrate_kbps == 0
            || request.max_bitrate_kbps == 0
            || request.min_bitrate_kbps > request.bitrate_kbps
            || request.bitrate_kbps > request.max_bitrate_kbps
        {
            return Err("bitrates must be positive and satisfy min <= target <= max".to_owned());
        }

        Ok(Self {
            agent_id: request.agent_id,
            source_id: request.source_id,
            codec: proto::CodecType::try_from(request.codec)
                .map_err(|_| format!("unknown video codec value {}", request.codec))?
                .try_into()?,
            resolution: request
                .resolution
                .ok_or_else(|| "video resolution is missing".to_owned())?
                .try_into()?,
            frame_rate: request.frame_rate,
            min_bitrate_kbps: request.min_bitrate_kbps,
            bitrate_kbps: request.bitrate_kbps,
            max_bitrate_kbps: request.max_bitrate_kbps,
        })
    }
}

impl From<SessionParams> for proto::OpenSessionRequest {
    fn from(params: SessionParams) -> Self {
        Self {
            agent_id: params.agent_id,
            source_id: params.source_id,
            codec: proto::CodecType::from(params.codec) as i32,
            resolution: Some(params.resolution.into()),
            frame_rate: params.frame_rate,
            min_bitrate_kbps: params.min_bitrate_kbps,
            bitrate_kbps: params.bitrate_kbps,
            max_bitrate_kbps: params.max_bitrate_kbps,
            ice_server: None,
        }
    }
}

/// Complete session request delivered to the selected agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionOptions {
    /// Agent that owns the session.
    pub agent_id: String,
    /// Selected capture source identifier.
    pub source_id: String,
    /// Selected video codec.
    pub codec: VideoCodec,
    /// Selected video resolution.
    pub resolution: VideoResolution,
    /// Selected target frame rate in frames per second.
    pub frame_rate: u32,
    /// Minimum encoder bitrate in kilobits per second.
    pub min_bitrate_kbps: u32,
    /// Selected target bitrate in kilobits per second.
    pub bitrate_kbps: u32,
    /// Maximum encoder bitrate in kilobits per second.
    pub max_bitrate_kbps: u32,
    /// ICE configuration allocated by the broker.
    pub ice_server: Option<RTCIceServer>,
}

impl From<SessionOptions> for proto::OpenSessionRequest {
    fn from(session: SessionOptions) -> Self {
        Self {
            agent_id: session.agent_id,
            source_id: session.source_id,
            codec: proto::CodecType::from(session.codec) as i32,
            resolution: Some(session.resolution.into()),
            frame_rate: session.frame_rate,
            min_bitrate_kbps: session.min_bitrate_kbps,
            bitrate_kbps: session.bitrate_kbps,
            max_bitrate_kbps: session.max_bitrate_kbps,
            ice_server: session.ice_server.map(Into::into),
        }
    }
}

impl TryFrom<proto::OpenSessionRequest> for SessionOptions {
    type Error = String;

    fn try_from(mut request: proto::OpenSessionRequest) -> Result<Self, Self::Error> {
        let ice_server = request.ice_server.take();
        let params = SessionParams::try_from(request)?;

        Ok(Self {
            agent_id: params.agent_id,
            source_id: params.source_id,
            codec: params.codec,
            resolution: params.resolution,
            frame_rate: params.frame_rate,
            min_bitrate_kbps: params.min_bitrate_kbps,
            bitrate_kbps: params.bitrate_kbps,
            max_bitrate_kbps: params.max_bitrate_kbps,
            ice_server: ice_server.map(Into::into),
        })
    }
}

/// Session setup data returned to the console in the response header.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionResponse {
    /// ICE configuration allocated by the broker.
    pub ice_server: Option<RTCIceServer>,
}

impl From<SessionResponse> for proto::OpenSessionResponse {
    fn from(response: SessionResponse) -> Self {
        Self {
            ice_server: response.ice_server.map(Into::into),
        }
    }
}

impl TryFrom<proto::OpenSessionResponse> for SessionResponse {
    type Error = String;

    fn try_from(response: proto::OpenSessionResponse) -> Result<Self, Self::Error> {
        Ok(Self {
            ice_server: response.ice_server.map(Into::into),
        })
    }
}

pub(crate) fn encode_header<T>(value: &T) -> Result<String, String>
where
    T: Serialize + ?Sized,
{
    serde_json::to_string(value).map_err(|error| error.to_string())
}

pub(crate) fn decode_header<T>(metadata: &HashMap<String, String>, name: &str) -> Result<T, String>
where
    T: DeserializeOwned,
{
    let value = metadata
        .get(name)
        .ok_or_else(|| format!("required header `{name}` is missing"))?;

    serde_json::from_str(value).map_err(|error| error.to_string())
}

/// Broker-owned session data passed to the gateway bridge.
pub struct OpenedSession {
    /// Internal broker session identifier.
    pub id: String,
    /// Session request to deliver to the selected agent.
    pub session: SessionOptions,
    /// Transport connected to the selected agent.
    pub transport: YamuxTransport,
}

/// Agent-side handler for one bidirectional session stream.
///
/// Session setup arrives separately in the protorpc request header. The
/// channels carry only WebRTC offer, answer, and ICE events. The handler must
/// return after starting its session worker. The returned receiver becomes the
/// console's signaling stream.
///
/// ```no_run
/// use tokio::sync::mpsc::{self, UnboundedReceiver};
/// use nictus_gateway::{Session, SessionHandler, Signal, async_trait};
///
/// struct Handler;
///
/// #[async_trait]
/// impl SessionHandler for Handler {
///     type Error = std::io::Error;
///
///     async fn on_session(
///         &self,
///         _session: Session,
///         _input: UnboundedReceiver<Signal>,
///     ) -> Result<UnboundedReceiver<Signal>, Self::Error> {
///         let (_output, receiver) = mpsc::unbounded_channel();
///
///         Ok(receiver)
///     }
/// }
/// ```
#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
pub trait SessionHandler: Send + Sync + 'static {
    /// Error returned when the session cannot be started.
    type Error: std::fmt::Display;

    /// Starts one session and returns its output receiver.
    async fn on_session(
        &self,
        options: SessionOptions,
        input: UnboundedReceiver<Signal>,
    ) -> Result<UnboundedReceiver<Signal>, Self::Error>;
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn spawn<F>(future: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    tokio::spawn(future);
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn spawn<F>(future: F)
where
    F: std::future::Future<Output = ()> + 'static,
{
    wasm_bindgen_futures::spawn_local(future);
}
