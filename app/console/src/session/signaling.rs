use std::sync::Arc;

use nictus_core::{
    codec::VideoCodecId,
    rtc::{
        VideoResolution as CoreVideoResolution,
        description::{
            RTCIceCandidate as CoreIceCandidate, RTCSessionDescription as CoreDescription,
            RTCSessionDescriptionType as CoreDescriptionType,
        },
    },
    session::{
        IceServer, MediaSessionSignaling, MediaSessionState, SessionInfo, Signal as CoreSignal,
        VideoSettings as CoreVideoSettings,
    },
};
use nictus_gateway::{
    RTCIceCandidate, RTCSessionDescription, RTCSessionDescriptionType, Session,
    Signal as GatewaySignal, VideoCodec, console::SessionSignalSender,
};

use crate::model::Model;

/// Core signaling adapter that forwards local WebRTC signals and state updates.
pub struct ConsoleSignaling {
    sender: SessionSignalSender,
    model: Arc<Model>,
}

impl ConsoleSignaling {
    /// Creates one adapter for an open gateway session.
    pub fn new(sender: SessionSignalSender, model: Arc<Model>) -> Self {
        Self { sender, model }
    }
}

impl MediaSessionSignaling for ConsoleSignaling {
    fn on_signal(&self, signal: CoreSignal) {
        if !self.sender.send(gateway_signal(signal)) {
            tracing::warn!("failed to queue local WebRTC signal for broker");
        }
    }

    fn on_state_change(&self, state: MediaSessionState) {
        self.model.set_session_state(state);
    }

    fn on_error(&self, message: &str) {
        self.model.push_error(message.to_owned());
    }
}

/// Converts broker session metadata into core session metadata.
pub fn core_session_info(session: &Session) -> SessionInfo {
    SessionInfo {
        id: session.id.clone(),
        settings: CoreVideoSettings {
            codec: core_codec(session.settings.codec),
            resolution: CoreVideoResolution {
                width: session.settings.resolution.width,
                height: session.settings.resolution.height,
            },
            fps: session.settings.fps,
            bitrate_kbps: session.settings.bitrate_kbps,
        },
        ice_servers: session
            .ice_servers
            .iter()
            .cloned()
            .map(|server| IceServer {
                urls: server.urls,
                username: server.username,
                credential: server.credential,
            })
            .collect(),
    }
}

/// Converts one remote gateway signal into a core receiver signal.
pub fn core_signal(signal: GatewaySignal) -> CoreSignal {
    match signal {
        GatewaySignal::Offer(description) => CoreSignal::Offer(core_description(description)),
        GatewaySignal::Answer(description) => CoreSignal::Answer(core_description(description)),
        GatewaySignal::IceCandidate(candidate) => CoreSignal::IceCandidate(CoreIceCandidate {
            candidate: candidate.candidate,
            sdp_mid: candidate.sdp_mid,
            sdp_mline_index: candidate.sdp_mline_index,
        }),
    }
}

/// Converts one local core signal into a gateway signal.
pub fn gateway_signal(signal: CoreSignal) -> GatewaySignal {
    match signal {
        CoreSignal::Offer(description) => GatewaySignal::Offer(gateway_description(description)),
        CoreSignal::Answer(description) => GatewaySignal::Answer(gateway_description(description)),
        CoreSignal::IceCandidate(candidate) => GatewaySignal::IceCandidate(RTCIceCandidate {
            candidate: candidate.candidate,
            sdp_mid: candidate.sdp_mid,
            sdp_mline_index: candidate.sdp_mline_index,
        }),
    }
}

fn core_codec(codec: VideoCodec) -> VideoCodecId {
    match codec {
        VideoCodec::AVC => VideoCodecId::AVC,
        VideoCodec::HEVC => VideoCodecId::HEVC,
        VideoCodec::AV1 => VideoCodecId::AV1,
    }
}

fn core_description(description: RTCSessionDescription) -> CoreDescription {
    CoreDescription {
        kind: match description.kind {
            RTCSessionDescriptionType::Offer => CoreDescriptionType::Offer,
            RTCSessionDescriptionType::PrAnswer => CoreDescriptionType::PrAnswer,
            RTCSessionDescriptionType::Answer => CoreDescriptionType::Answer,
            RTCSessionDescriptionType::Rollback => CoreDescriptionType::Rollback,
        },
        sdp: description.sdp,
    }
}

fn gateway_description(description: CoreDescription) -> RTCSessionDescription {
    RTCSessionDescription {
        kind: match description.kind {
            CoreDescriptionType::Offer => RTCSessionDescriptionType::Offer,
            CoreDescriptionType::PrAnswer => RTCSessionDescriptionType::PrAnswer,
            CoreDescriptionType::Answer => RTCSessionDescriptionType::Answer,
            CoreDescriptionType::Rollback => RTCSessionDescriptionType::Rollback,
        },
        sdp: description.sdp,
    }
}
