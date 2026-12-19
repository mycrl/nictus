//! Runtime codec discovery for encoder and decoder implementations.

use std::sync::Arc;

use crate::{
    codec::decoder::{VideoDecoder, VideoDecoderBackend},
    codec::{RuntimeCodecProbe, VideoCodec, VideoCodecId, VideoCodecType},
    graphics::Graphics,
};

/// One video codec with an available encoder implementation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoCodecInfo {
    /// Codec identity.
    pub id: VideoCodecId,
    /// SDP format name.
    pub sdp_name: &'static str,
    /// Whether an encoder backend is available.
    pub encoder_available: bool,
    /// Whether the encoder backend uses hardware acceleration.
    pub encoder_hardware: bool,
}

/// Codec discovery for the current machine and graphics devices.
pub struct VideoCodecCatalog;

impl VideoCodecCatalog {
    /// Returns every codec with an encoder available on `graphics`.
    ///
    /// ```no_run
    /// use std::sync::Arc;
    ///
    /// use nictus_core::{codec::VideoCodecCatalog, graphics::Graphics};
    ///
    /// fn list(graphics: &Arc<Graphics>) {
    ///     for codec in VideoCodecCatalog::available(graphics) {
    ///         println!("{:?}: hardware={}", codec.id, codec.encoder_hardware);
    ///     }
    /// }
    /// ```
    pub fn available(graphics: &Arc<Graphics>) -> Vec<VideoCodecInfo> {
        [VideoCodecId::AVC, VideoCodecId::HEVC, VideoCodecId::AV1]
            .into_iter()
            .filter_map(|id| {
                let encoders = Self::encoder_implementations(id, graphics);
                (!encoders.is_empty()).then(|| VideoCodecInfo {
                    id,
                    sdp_name: match id {
                        VideoCodecId::AV1 => "AV1",
                        VideoCodecId::AVC => "H264",
                        VideoCodecId::HEVC => "H265",
                    },
                    encoder_available: true,
                    encoder_hardware: encoders
                        .iter()
                        .any(|codec| !matches!(codec, VideoCodec::Fallback(_))),
                })
            })
            .collect()
    }

    /// Returns encoder implementations available for `id`.
    ///
    /// ```no_run
    /// use std::sync::Arc;
    ///
    /// use nictus_core::{codec::{VideoCodecCatalog, VideoCodecId}, graphics::Graphics};
    ///
    /// fn encoders(graphics: &Arc<Graphics>) {
    ///     let _ = VideoCodecCatalog::encoder_implementations(VideoCodecId::AVC, graphics);
    /// }
    /// ```
    pub fn encoder_implementations(id: VideoCodecId, graphics: &Arc<Graphics>) -> Vec<VideoCodec> {
        RuntimeCodecProbe::new(graphics.clone()).probe(VideoCodecType::Encoder(id))
    }

    /// Returns decoder implementations available for `id` on `graphics`.
    ///
    /// ```no_run
    /// use std::sync::Arc;
    ///
    /// use nictus_core::{codec::{VideoCodecCatalog, VideoCodecId}, graphics::Graphics};
    ///
    /// fn decoders(graphics: &Arc<Graphics>) {
    ///     let _ = VideoCodecCatalog::decoder_implementations(VideoCodecId::HEVC, graphics);
    /// }
    /// ```
    pub fn decoder_implementations(
        id: VideoCodecId,
        graphics: &Arc<Graphics>,
    ) -> Vec<VideoDecoderBackend> {
        let mut implementations = Vec::with_capacity(2);
        if VideoDecoder::new(id, VideoDecoderBackend::D3d11Va, Some(graphics.clone())).is_ok() {
            implementations.push(VideoDecoderBackend::D3d11Va);
        }
        if VideoDecoder::new(id, VideoDecoderBackend::Software, None).is_ok() {
            implementations.push(VideoDecoderBackend::Software);
        }

        implementations
    }

    /// Returns the first codec with an encoder available.
    ///
    /// ```no_run
    /// use std::sync::Arc;
    ///
    /// use nictus_core::{codec::VideoCodecCatalog, graphics::Graphics};
    ///
    /// fn preferred(graphics: &Arc<Graphics>) {
    ///     println!("{:?}", VideoCodecCatalog::default_encoder(graphics));
    /// }
    /// ```
    pub fn default_encoder(graphics: &Arc<Graphics>) -> Option<VideoCodecId> {
        let codecs = Self::available(graphics);
        codecs
            .iter()
            .find(|codec| codec.encoder_hardware)
            .or_else(|| codecs.first())
            .map(|codec| codec.id)
    }

    /// Returns the first codec with a decoder available.
    ///
    /// ```no_run
    /// use std::sync::Arc;
    ///
    /// use nictus_core::{codec::VideoCodecCatalog, graphics::Graphics};
    ///
    /// fn preferred(graphics: &Arc<Graphics>) {
    ///     println!("{:?}", VideoCodecCatalog::default_decoder(graphics));
    /// }
    /// ```
    pub fn default_decoder(graphics: &Arc<Graphics>) -> Option<VideoCodecId> {
        [VideoCodecId::AVC, VideoCodecId::HEVC, VideoCodecId::AV1]
            .into_iter()
            .find(|id| !Self::decoder_implementations(*id, graphics).is_empty())
    }
}
