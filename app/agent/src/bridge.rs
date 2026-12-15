//! Gateway-to-core adaptation for the reference agent application.

use nictus_core::session::{
    IceCandidate, IceServer, SessionDescription, SessionDescriptionType, SessionInfo,
    Signal as CoreSignal, VideoCodec as CoreVideoCodec, VideoResolution, VideoSettings,
};

use nictus_gateway::{
    RTCIceCandidate as GatewayIceCandidate, RTCIceServer as GatewayIceServer,
    RTCSessionDescription as GatewayDescription,
    RTCSessionDescriptionType as GatewayDescriptionType, Session as GatewaySession,
    Signal as GatewaySignal, VideoCodec as GatewayVideoCodec,
};

/// Converts one gateway session request into the core media description.
pub(crate) fn session(session: &GatewaySession) -> SessionInfo {
    SessionInfo {
        id: session.id.clone(),
        settings: VideoSettings {
            codec: video_codec(session.settings.codec),
            resolution: VideoResolution {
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
            .map(ice_server)
            .collect(),
    }
}

/// Converts one gateway signal into a core signaling message.
pub(crate) fn signal_to_core(signal: GatewaySignal) -> CoreSignal {
    match signal {
        GatewaySignal::Offer(description) => CoreSignal::Offer(session_description(description)),
        GatewaySignal::Answer(description) => CoreSignal::Answer(session_description(description)),
        GatewaySignal::IceCandidate(candidate) => {
            CoreSignal::IceCandidate(ice_candidate(candidate))
        }
    }
}

/// Converts one core signaling message into a gateway signal.
pub(crate) fn signal_to_gateway(signal: CoreSignal) -> GatewaySignal {
    match signal {
        CoreSignal::Offer(description) => GatewaySignal::Offer(gateway_description(description)),
        CoreSignal::Answer(description) => GatewaySignal::Answer(gateway_description(description)),
        CoreSignal::IceCandidate(candidate) => {
            GatewaySignal::IceCandidate(gateway_candidate(candidate))
        }
    }
}

fn video_codec(codec: GatewayVideoCodec) -> CoreVideoCodec {
    match codec {
        GatewayVideoCodec::H264 => CoreVideoCodec::H264,
        GatewayVideoCodec::Hevc => CoreVideoCodec::Hevc,
        GatewayVideoCodec::Av1 => CoreVideoCodec::Av1,
    }
}

fn ice_server(server: GatewayIceServer) -> IceServer {
    IceServer {
        urls: server.urls,
        username: server.username,
        credential: server.credential,
    }
}

fn session_description(description: GatewayDescription) -> SessionDescription {
    SessionDescription {
        kind: description_type(description.kind),
        sdp: description.sdp,
    }
}

fn description_type(kind: GatewayDescriptionType) -> SessionDescriptionType {
    match kind {
        GatewayDescriptionType::Offer => SessionDescriptionType::Offer,
        GatewayDescriptionType::PrAnswer => SessionDescriptionType::PrAnswer,
        GatewayDescriptionType::Answer => SessionDescriptionType::Answer,
        GatewayDescriptionType::Rollback => SessionDescriptionType::Rollback,
    }
}

fn ice_candidate(candidate: GatewayIceCandidate) -> IceCandidate {
    IceCandidate {
        candidate: candidate.candidate,
        sdp_mid: candidate.sdp_mid,
        sdp_mline_index: candidate.sdp_mline_index,
    }
}

fn gateway_description(description: SessionDescription) -> GatewayDescription {
    GatewayDescription {
        kind: match description.kind {
            SessionDescriptionType::Offer => GatewayDescriptionType::Offer,
            SessionDescriptionType::PrAnswer => GatewayDescriptionType::PrAnswer,
            SessionDescriptionType::Answer => GatewayDescriptionType::Answer,
            SessionDescriptionType::Rollback => GatewayDescriptionType::Rollback,
        },
        sdp: description.sdp,
    }
}

fn gateway_candidate(candidate: IceCandidate) -> GatewayIceCandidate {
    GatewayIceCandidate {
        candidate: candidate.candidate,
        sdp_mid: candidate.sdp_mid,
        sdp_mline_index: candidate.sdp_mline_index,
    }
}
