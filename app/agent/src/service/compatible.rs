//! Conversions between Gateway's protocol-facing types and Core's media and
//! signaling types.
//!
//! The Gateway crate intentionally keeps protocol DTOs independent from the
//! Windows-only Core crate. This application binary is the composition layer,
//! so all cross-boundary conversion stays here.

use nictus_core::{
    codec::VideoCodecId,
    rtc::description::{RTCIceCandidate, RTCSessionDescription, RTCSessionDescriptionType},
    session::{IceServer, Signal, VideoResolution},
};

use nictus_gateway::{
    Capabilities as ICapabilities, RTCIceCandidate as IRTCIceCandidate,
    RTCIceServer as IRTCIceServer, RTCSessionDescription as IRTCSessionDescription,
    RTCSessionDescriptionType as IRTCSessionDescriptionType, Signal as ISignal,
    VideoCodec as IVideoCodec, VideoResolution as IVideoResolution,
};

use crate::configure::Capabilities;

/// Application-local conversion used for values crossing the Core/Gateway
/// boundary.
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
