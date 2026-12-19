//! WebRTC encoder factory and codec adapter for the concrete FFmpeg backends.

use std::{sync::Arc, task::Poll};

use crate::{
    codec::encoder::{VideoEncoder, VideoEncoderError, VideoEncoderOptions},
    codec::{FrameTimestampTracker, VideoCodec, VideoCodecId, VideoFrame, VideoFrameType},
    graphics::Graphics,
    rtc::codec::{
        CodecResult, ICodecError, ICodecSupport, IEncodedImage, IEncoderInfo,
        IRateControlParameters, ISdpVideoFormat, IVideoCodecSettings, IVideoEncoder,
        IVideoEncoderFactory, IVideoEncoderOptions,
    },
};

fn encoder_error(error: VideoEncoderError) -> ICodecError {
    match error {
        VideoEncoderError::CodecNotFound
        | VideoEncoderError::InvalidCodec
        | VideoEncoderError::UnsupportedFrame
        | VideoEncoderError::FrameKindMismatch
        | VideoEncoderError::UnsupportedTextureFormat => {
            ICodecError::Unsupported("video encoder does not support this input")
        }
        VideoEncoderError::InvalidDimensions
        | VideoEncoderError::InvalidFrameRate
        | VideoEncoderError::InvalidBitrate
        | VideoEncoderError::InvalidSoftwareFrame
        | VideoEncoderError::TextureSizeMismatch
        | VideoEncoderError::TextureDeviceMismatch => {
            ICodecError::InvalidArgument("video encoder configuration is invalid")
        }
        VideoEncoderError::CreateHardwareDevice
        | VideoEncoderError::InitHardwareDevice
        | VideoEncoderError::CreateHardwareFrames
        | VideoEncoderError::InitHardwareFrames
        | VideoEncoderError::CreateQsvDevice
        | VideoEncoderError::CreateQsvFrames
        | VideoEncoderError::CreateContext
        | VideoEncoderError::CreatePacket
        | VideoEncoderError::CreateFrame
        | VideoEncoderError::ReferenceHardwareFrames
        | VideoEncoderError::CreateFrameBuffer
        | VideoEncoderError::TextureConversionFailed => {
            ICodecError::ResourceExhausted("video encoder resource allocation failed")
        }
        _ => ICodecError::Internal("video encoder operation failed"),
    }
}

pub(crate) struct NictusVideoEncoderFactory {
    codec: VideoCodec,
    codec_id: VideoCodecId,
    graphics: Arc<Graphics>,
}

impl NictusVideoEncoderFactory {
    pub(crate) fn new(codec: VideoCodec, codec_id: VideoCodecId, graphics: Arc<Graphics>) -> Self {
        Self {
            codec,
            codec_id,
            graphics,
        }
    }
}

impl IVideoEncoderFactory for NictusVideoEncoderFactory {
    fn get_supported_formats(&self) -> Vec<ISdpVideoFormat> {
        vec![self.codec_id.into()]
    }

    fn query_codec_support(
        &self,
        format: &ISdpVideoFormat,
        scalability_mode: Option<&str>,
    ) -> ICodecSupport {
        ICodecSupport {
            is_supported: format.codec_id == self.codec_id
                && scalability_mode
                    .is_none_or(|mode| mode.is_empty() || mode.eq_ignore_ascii_case("L1T1")),
            is_power_efficient: !matches!(self.codec, VideoCodec::Fallback(_)),
        }
    }

    fn create(&self, format: &ISdpVideoFormat) -> CodecResult<Box<dyn IVideoEncoder>> {
        if format.codec_id != self.codec_id {
            return Err(ICodecError::Unsupported(
                "requested encoder codec does not match this factory",
            ));
        }

        tracing::info!(
            target: "codec.lifecycle",
            codec = ?self.codec,
            implementation = self.codec.codec_name(),
            "WebRTC video encoder instance created"
        );

        Ok(Box::new(NictusVideoEncoder::new(
            self.codec,
            self.codec_id,
            self.graphics.clone(),
        )))
    }
}

struct NictusVideoEncoder {
    codec: VideoCodec,
    codec_id: VideoCodecId,
    graphics: Arc<Graphics>,
    settings: Option<IVideoCodecSettings>,
    encoder: Option<VideoEncoder>,
    timestamps: FrameTimestampTracker,
    force_initial_keyframe: bool,
}

impl NictusVideoEncoder {
    fn new(codec: VideoCodec, codec_id: VideoCodecId, graphics: Arc<Graphics>) -> Self {
        Self {
            codec,
            codec_id,
            graphics,
            settings: None,
            encoder: None,
            timestamps: FrameTimestampTracker::new(),
            force_initial_keyframe: false,
        }
    }

    fn create_backend(&self, settings: IVideoCodecSettings) -> CodecResult<VideoEncoder> {
        let fps = settings.max_framerate.clamp(1, u32::from(u8::MAX)) as u8;
        let min_bitrate = settings.min_bitrate.max(1);
        let max_bitrate = settings.max_bitrate.max(min_bitrate);
        let bitrate = settings.start_bitrate.clamp(min_bitrate, max_bitrate);

        VideoEncoder::new(
            VideoEncoderOptions {
                codec: self.codec,
                width: u32::from(settings.width),
                height: u32::from(settings.height),
                fps,
                bitrate,
                max_bitrate,
                min_bitrate,
            },
            self.graphics.clone(),
        )
        .map_err(|error| {
            tracing::error!(
                target: "codec.lifecycle",
                implementation = self.codec.codec_name(),
                %error,
                "failed to initialize video encoder backend"
            );

            encoder_error(error)
        })
    }
}

impl IVideoEncoder for NictusVideoEncoder {
    fn get_encoder_info(&self) -> IEncoderInfo {
        let hardware = !matches!(self.codec, VideoCodec::Fallback(_));

        IEncoderInfo {
            implementation_name: format!("ffmpeg-{}", self.codec.codec_name()),
            is_hardware_accelerated: hardware,
            supports_native_handle: hardware,
            has_trusted_rate_controller: false,
            requested_resolution_alignment: 2,
        }
    }

    fn init(
        &mut self,
        settings: IVideoCodecSettings,
        _options: IVideoEncoderOptions,
    ) -> CodecResult<()> {
        if settings.ty != self.codec_id {
            return Err(ICodecError::InvalidArgument(
                "encoder settings use a different codec",
            ));
        }

        if settings.width == 0 || settings.height == 0 || settings.max_framerate == 0 {
            return Err(ICodecError::InvalidArgument(
                "encoder dimensions and frame rate must be non-zero",
            ));
        }

        self.encoder = Some(self.create_backend(settings)?);
        self.settings = Some(settings);
        self.timestamps.clear();
        self.force_initial_keyframe = true;

        tracing::info!(
            target: "codec.lifecycle",
            implementation = self.codec.codec_name(),
            settings = ?settings,
            "video encoder initialized"
        );

        Ok(())
    }

    fn encode(&mut self, mut frame: VideoFrame, types: &[VideoFrameType]) -> CodecResult<()> {
        if self.settings.is_none() {
            return Err(ICodecError::InvalidArgument(
                "encoder must be initialized before encoding",
            ));
        }

        self.encoder.as_ref().ok_or(ICodecError::InvalidArgument(
            "encoder must be initialized before encoding",
        ))?;

        if self.force_initial_keyframe {
            frame.ty = VideoFrameType::Key;

            tracing::debug!(
                target: "codec.lifecycle",
                implementation = self.codec.codec_name(),
                "forcing initial video keyframe"
            );
        } else if types.contains(&VideoFrameType::Key) {
            frame.ty = VideoFrameType::Key;
        } else if !types.is_empty() {
            frame.ty = VideoFrameType::Delta;
        }

        let pts = (u128::from(frame.timestamp_us) * 90 / 1000).min(i64::MAX as u128) as i64;
        let rtp_timestamp = frame.rtp_timestamp;
        let capture_timestamp_us = frame.timestamp_us.min(i64::MAX as u64) as i64;

        let encoder = self.encoder.as_mut().expect("encoder was checked above");
        match encoder.encode(frame).map_err(encoder_error)? {
            Poll::Ready(()) => {}
            Poll::Pending => {
                tracing::warn!("video encoder input queue is full");
            }
        }

        self.force_initial_keyframe = false;
        self.timestamps
            .insert(pts, rtp_timestamp, capture_timestamp_us);

        Ok(())
    }

    fn next_encoded_image(&mut self) -> CodecResult<Option<IEncodedImage>> {
        let Some(encoder) = self.encoder.as_mut() else {
            return Ok(None);
        };

        let packet = match encoder.next_packet().map_err(encoder_error)? {
            Poll::Ready(packet) => packet,
            Poll::Pending => return Ok(None),
        };

        let settings = self.settings.expect("initialized encoder has settings");
        let (rtp_timestamp, capture_timestamp_us) = self.timestamps.resolve(packet.pts());

        Ok(Some(IEncodedImage {
            data: Arc::from(packet.bytes()),
            ty: if packet.is_keyframe() {
                VideoFrameType::Key
            } else {
                VideoFrameType::Delta
            },
            width: u32::from(settings.width),
            height: u32::from(settings.height),
            rtp_timestamp,
            capture_timestamp_us,
        }))
    }

    fn set_rates(&mut self, parameters: IRateControlParameters) -> CodecResult<()> {
        let Some(mut settings) = self.settings else {
            return Ok(());
        };

        tracing::debug!(
            target: "codec.lifecycle",
            implementation = self.codec.codec_name(),
            parameters = ?parameters,
            settings = ?settings,
            "video rate control requested"
        );

        let bitrate = if parameters.bitrate == 0 {
            parameters.target_bitrate
        } else {
            parameters.bitrate
        }
        .max(1);

        let fps = if parameters.fps.is_finite() && parameters.fps > 0.0 {
            parameters.fps.round().min(u32::MAX as f32) as u32
        } else {
            settings.max_framerate
        };

        let min_bitrate = settings.min_bitrate.max(1);
        let max_bitrate = settings.max_bitrate.max(min_bitrate);
        let bitrate = bitrate.clamp(min_bitrate, max_bitrate);

        if let Some(encoder) = self.encoder.as_mut() {
            encoder
                .set_rates(bitrate, max_bitrate, fps)
                .map_err(|error| {
                    tracing::error!(
                        target: "codec.lifecycle",
                        implementation = self.codec.codec_name(),
                        bitrate,
                        max_bitrate,
                        fps,
                        %error,
                        "failed to update video encoder rates"
                    );

                    encoder_error(error)
                })?;
        }

        let _ = parameters.bandwidth;

        if settings.start_bitrate != bitrate || settings.max_framerate != fps {
            settings.start_bitrate = bitrate;
            settings.max_framerate = fps;

            tracing::debug!(
                target: "codec.lifecycle",
                implementation = self.codec.codec_name(),
                parameters = ?parameters,
                settings = ?settings,
                rc_buffer_bytes = settings.start_bitrate / 8,
                backend_active = self.encoder.is_some(),
                "video encoder rate configuration updated"
            );
        }

        self.settings = Some(settings);

        Ok(())
    }

    fn release(&mut self) {
        if self.encoder.take().is_some() {
            tracing::info!(
                target: "codec.lifecycle",
                implementation = self.codec.codec_name(),
                settings = ?self.settings,
                "video encoder released with pending packet metadata"
            );

            // Pending output metadata no longer has a backend that can consume
            // it.
        }

        self.timestamps.clear();
        self.force_initial_keyframe = false;
    }
}

impl Drop for NictusVideoEncoder {
    fn drop(&mut self) {
        if self.encoder.is_some() {
            tracing::info!(
                target: "codec.lifecycle",
                implementation = self.codec.codec_name(),
                "dropping live video encoder without explicit release"
            );

            // The backend field is released immediately after this hook
            // returns.
        }
    }
}
