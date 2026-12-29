//! Conversions between protocol-facing types and Core's media and signaling
//! types.
//!
//! Gateway and `nictus-agent-bridge` intentionally keep their DTOs independent
//! from the Windows-only Core crate. This application binary is the composition
//! layer, so all cross-boundary conversion stays here.

use nictus_core::{
    codec::{VideoCodec as CoreVideoCodec, VideoCodecId},
    rtc::connection::{RTCFieldTrial, RTCFieldTrials, RTCPlayoutDelayFieldTrial},
    rtc::description::{RTCIceCandidate, RTCSessionDescription, RTCSessionDescriptionType},
    session::{
        IceServer, MediaSessionConfig, MediaSessionState, Signal, VideoResolution,
        VideoStreamConfig,
    },
};

use nictus_gateway::{
    Capabilities as ICapabilities, RTCIceCandidate as IRTCIceCandidate,
    RTCIceServer as IRTCIceServer, RTCSessionDescription as IRTCSessionDescription,
    RTCSessionDescriptionType as IRTCSessionDescriptionType, Signal as ISignal,
    VideoCodec as IVideoCodec, VideoResolution as IVideoResolution,
};

use crate::configure::Capabilities;

/// Application-local conversion used for values crossing Core's protocol
/// boundaries.
///
/// Keeping this trait explicit avoids adding Gateway protocol knowledge to
/// Core while still allowing call sites to use a uniform `.convert()` chain.
pub trait Convert<T>: Sized {
    /// Converts this type into the (usually inferred) input type.
    fn convert(self) -> T;
}

macro_rules! impl_convert {
    // Standard Field Enumeration
    (
        enum ($a:path), ($b:path) {
            $($variant:ident),* $(,)?
        }
    ) => {
        impl Convert<$b> for $a {
            fn convert(self) -> $b {
                match self {
                    $(Self::$variant => <$b>::$variant,)*
                }
            }
        }

        impl Convert<$a> for $b {
            fn convert(self) -> $a {
                match self {
                    $(Self::$variant => <$a>::$variant,)*
                }
            }
        }
    };

    // Single-field tuple enum
    (
        tuple ($a:path), ($b:path) {
            $($variant:ident),* $(,)?
        }
    ) => {
        impl Convert<$b> for $a {
            fn convert(self) -> $b {
                match self {
                    $(Self::$variant(value) => <$b>::$variant(value.convert()),)*
                }
            }
        }

        impl Convert<$a> for $b {
            fn convert(self) -> $a {
                match self {
                    $(Self::$variant(value) => <$a>::$variant(value.convert()),)*
                }
            }
        }
    };

    // struct
    (
        struct ($a:path), ($b:path) {
            $($field:ident $(=> $convert:ident)?),* $(,)?
        }
    ) => {
        impl Convert<$b> for $a {
            fn convert(self) -> $b {
                $b {
                    $($field: self.$field $(.$convert())?,)*
                }
            }
        }

        impl Convert<$a> for $b {
            fn convert(self) -> $a {
                $a {
                    $($field: self.$field $(.$convert())?,)*
                }
            }
        }
    };
}

impl_convert! {
    enum (RTCSessionDescriptionType), (IRTCSessionDescriptionType) {
        Offer,
        PrAnswer,
        Answer,
        Rollback,
    }
}

impl_convert! {
    enum (IVideoCodec), (VideoCodecId) {
        AVC,
        AV1,
        HEVC,
    }
}

impl_convert! {
    struct (IVideoResolution), (VideoResolution) {
        width,
        height,
    }
}

impl_convert! {
    struct (RTCSessionDescription), (IRTCSessionDescription) {
        sdp,
        kind => convert,
    }
}

impl_convert! {
    struct (IceServer), (IRTCIceServer) {
        urls,
        username,
        credential,
    }
}

impl Convert<IRTCIceCandidate> for RTCIceCandidate {
    /// Core requires a string media-section tag; Gateway models it as optional.
    fn convert(self) -> IRTCIceCandidate {
        IRTCIceCandidate {
            candidate: self.candidate,
            sdp_mid: Some(self.sdp_mid),
            sdp_mline_index: Some(self.sdp_mline_index),
        }
    }
}

impl Convert<RTCIceCandidate> for IRTCIceCandidate {
    /// Missing media-section metadata is normalized to Core's empty/default
    /// values before the candidate is applied.
    fn convert(self) -> RTCIceCandidate {
        RTCIceCandidate {
            candidate: self.candidate,
            sdp_mid: self.sdp_mid.unwrap_or_default(),
            sdp_mline_index: self.sdp_mline_index.unwrap_or(0),
        }
    }
}

impl Convert<ICapabilities> for Capabilities {
    /// Copies the configured capability lists into the registration DTO.
    fn convert(self) -> ICapabilities {
        ICapabilities {
            codecs: self.codecs.into_iter().map(|item| item.convert()).collect(),
            resolutions: self
                .resolutions
                .into_iter()
                .map(|item| item.convert())
                .collect(),
            frame_rates: self.frame_rates,
            bitrate_kbps: self.bitrate_kbps,
        }
    }
}

impl Convert<ISignal> for Signal {
    /// Maps local Core signaling into the Gateway session event representation.
    fn convert(self) -> ISignal {
        match self {
            Self::Offer(item) => ISignal::Offer(item.convert()),
            Self::Answer(item) => ISignal::Answer(item.convert()),
            Self::IceCandidate(item) => ISignal::IceCandidate(item.convert()),
        }
    }
}

impl Convert<Signal> for ISignal {
    /// Maps Gateway session events back into signals consumed by Core.
    fn convert(self) -> Signal {
        match self {
            Self::Offer(item) => Signal::Offer(item.convert()),
            Self::Answer(item) => Signal::Answer(item.convert()),
            Self::IceCandidate(item) => Signal::IceCandidate(item.convert()),
        }
    }
}

impl_convert! {
    enum (VideoCodecId), (nictus_agent_bridge::VideoCodecId) {
        AV1,
        AVC,
        HEVC,
    }
}

impl Convert<nictus_agent_bridge::VideoCodec> for CoreVideoCodec {
    fn convert(self) -> nictus_agent_bridge::VideoCodec {
        match self {
            Self::Nvidia(codec) => nictus_agent_bridge::VideoCodec::Nvidia(codec.convert()),
            Self::Qsv(codec) => nictus_agent_bridge::VideoCodec::Qsv(codec.convert()),
            Self::Fallback => nictus_agent_bridge::VideoCodec::Fallback,
        }
    }
}

impl Convert<CoreVideoCodec> for nictus_agent_bridge::VideoCodec {
    fn convert(self) -> CoreVideoCodec {
        match self {
            Self::Nvidia(codec) => CoreVideoCodec::Nvidia(codec.convert()),
            Self::Qsv(codec) => CoreVideoCodec::Qsv(codec.convert()),
            Self::Fallback => CoreVideoCodec::Fallback,
        }
    }
}

impl_convert! {
    struct (VideoResolution), (nictus_agent_bridge::VideoResolution) {
        width,
        height,
    }
}

impl_convert! {
    struct (VideoStreamConfig), (nictus_agent_bridge::VideoStreamConfig) {
        codec => convert,
        resolution => convert,
        fps,
        min_bitrate_kbps,
        bitrate_kbps,
        max_bitrate_kbps,
    }
}

impl_convert! {
    struct (IceServer), (nictus_agent_bridge::IceServer) {
        urls,
        username,
        credential,
    }
}

impl_convert! {
    struct (RTCFieldTrial), (nictus_agent_bridge::RTCFieldTrial) {
        name,
        value,
    }
}

impl_convert! {
    struct (RTCPlayoutDelayFieldTrial), (nictus_agent_bridge::RTCPlayoutDelayFieldTrial) {
        min_ms,
        max_ms,
    }
}

impl Convert<nictus_agent_bridge::RTCFieldTrials> for RTCFieldTrials {
    fn convert(self) -> nictus_agent_bridge::RTCFieldTrials {
        nictus_agent_bridge::RTCFieldTrials {
            force_send_playout_delay: self.force_send_playout_delay.map(Convert::convert),
            congestion_window_queue_size_ms: self.congestion_window_queue_size_ms,
            congestion_window_min_bitrate_bps: self.congestion_window_min_bitrate_bps,
            congestion_window_drop_frame: self.congestion_window_drop_frame,
            pacing_factor: self.pacing_factor,
            alr_probing: self.alr_probing,
            pacer_drain_queue: self.pacer_drain_queue,
            pacer_fast_retransmissions: self.pacer_fast_retransmissions,
            bwe_rapid_recovery_experiment: self.bwe_rapid_recovery_experiment,
            custom: self.custom.into_iter().map(Convert::convert).collect(),
        }
    }
}

impl Convert<RTCFieldTrials> for nictus_agent_bridge::RTCFieldTrials {
    fn convert(self) -> RTCFieldTrials {
        RTCFieldTrials {
            force_send_playout_delay: self.force_send_playout_delay.map(Convert::convert),
            congestion_window_queue_size_ms: self.congestion_window_queue_size_ms,
            congestion_window_min_bitrate_bps: self.congestion_window_min_bitrate_bps,
            congestion_window_drop_frame: self.congestion_window_drop_frame,
            pacing_factor: self.pacing_factor,
            alr_probing: self.alr_probing,
            pacer_drain_queue: self.pacer_drain_queue,
            pacer_fast_retransmissions: self.pacer_fast_retransmissions,
            bwe_rapid_recovery_experiment: self.bwe_rapid_recovery_experiment,
            custom: self.custom.into_iter().map(Convert::convert).collect(),
        }
    }
}

impl Convert<nictus_agent_bridge::MediaSessionConfig> for MediaSessionConfig {
    fn convert(self) -> nictus_agent_bridge::MediaSessionConfig {
        nictus_agent_bridge::MediaSessionConfig {
            id: self.id,
            video: self.video.convert(),
            active_offer: self.active_offer,
            audio_enabled: self.audio_enabled,
            ice_servers: self.ice_servers.into_iter().map(Convert::convert).collect(),
            ice_candidate_pool_size: self.ice_candidate_pool_size,
            pacer_burst_interval_ms: self.pacer_burst_interval_ms,
            field_trials: self.field_trials.map(Convert::convert),
            encoder_implementation: self.encoder_implementation.map(Convert::convert),
        }
    }
}

impl Convert<MediaSessionConfig> for nictus_agent_bridge::MediaSessionConfig {
    fn convert(self) -> MediaSessionConfig {
        MediaSessionConfig {
            id: self.id,
            video: self.video.convert(),
            active_offer: self.active_offer,
            audio_enabled: self.audio_enabled,
            ice_servers: self.ice_servers.into_iter().map(Convert::convert).collect(),
            ice_candidate_pool_size: self.ice_candidate_pool_size,
            pacer_burst_interval_ms: self.pacer_burst_interval_ms,
            field_trials: self.field_trials.map(Convert::convert),
            encoder_implementation: self.encoder_implementation.map(Convert::convert),
        }
    }
}

impl_convert! {
    enum (RTCSessionDescriptionType), (nictus_agent_bridge::SessionDescriptionType) {
        Offer,
        PrAnswer,
        Answer,
        Rollback,
    }
}

impl_convert! {
    struct (RTCSessionDescription), (nictus_agent_bridge::SessionDescription) {
        kind => convert,
        sdp,
    }
}

impl_convert! {
    struct (RTCIceCandidate), (nictus_agent_bridge::IceCandidate) {
        candidate,
        sdp_mid,
        sdp_mline_index,
    }
}

impl Convert<nictus_agent_bridge::Signal> for Signal {
    fn convert(self) -> nictus_agent_bridge::Signal {
        match self {
            Self::Offer(item) => nictus_agent_bridge::Signal::Offer(item.convert()),
            Self::Answer(item) => nictus_agent_bridge::Signal::Answer(item.convert()),
            Self::IceCandidate(item) => nictus_agent_bridge::Signal::IceCandidate(item.convert()),
        }
    }
}

impl Convert<Signal> for nictus_agent_bridge::Signal {
    fn convert(self) -> Signal {
        match self {
            Self::Offer(item) => Signal::Offer(item.convert()),
            Self::Answer(item) => Signal::Answer(item.convert()),
            Self::IceCandidate(item) => Signal::IceCandidate(item.convert()),
        }
    }
}

impl_convert! {
    enum (MediaSessionState), (nictus_agent_bridge::MediaSessionState) {
        New,
        Connecting,
        Connected,
        Disconnected,
        Failed,
        Closed,
    }
}
