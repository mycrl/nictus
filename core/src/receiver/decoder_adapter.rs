//! WebRTC decoder factory backed by the shared D3D11 FFmpeg decoders.

use std::{collections::VecDeque, sync::Arc};

use crate::{
    codec::{
        DecodedVideoFrame, VideoCodecId,
        decoder::{EncodedVideoFrame, VideoDecoder, VideoDecoderBackend, VideoDecoderError},
    },
    graphics::Graphics,
    rtc::codec::{
        CodecResult, ICodecError, IEncodedImage, ISdpVideoFormat, IVideoDecoder,
        IVideoDecoderFactory, IVideoDecoderOptions, IVideoDecoderSettings,
    },
};

fn map_error(error: VideoDecoderError) -> ICodecError {
    match error {
        VideoDecoderError::CodecNotFound
        | VideoDecoderError::UnsupportedPixelFormat
        | VideoDecoderError::InitHardwareDevice => {
            ICodecError::Unsupported("video decoder backend is unavailable")
        }
        VideoDecoderError::CreateContext
        | VideoDecoderError::CreateBuffer
        | VideoDecoderError::OpenCodec => {
            ICodecError::ResourceExhausted("video decoder allocation failed")
        }
        VideoDecoderError::Busy => ICodecError::ResourceExhausted("video decoder is busy"),
        _ => ICodecError::Internal("video decoder operation failed"),
    }
}

pub(crate) struct NictusVideoDecoderFactory {
    graphics: Arc<Graphics>,
    backends: Vec<(VideoCodecId, VideoDecoderBackend)>,
}

impl NictusVideoDecoderFactory {
    pub(crate) fn new(
        graphics: Arc<Graphics>,
        codecs: impl IntoIterator<Item = VideoCodecId>,
        allow_software: bool,
    ) -> Self {
        let mut backends = Vec::new();
        for codec in codecs {
            let hardware =
                VideoDecoder::new(codec, VideoDecoderBackend::D3d11Va, Some(graphics.clone()))
                    .is_ok();

            if hardware {
                backends.push((codec, VideoDecoderBackend::D3d11Va));
            } else if allow_software
                && VideoDecoder::new(codec, VideoDecoderBackend::Software, None).is_ok()
            {
                tracing::warn!(
                    target: "codec.lifecycle",
                    ?codec,
                    "D3D11VA decoder is unavailable; using software decoding"
                );
                backends.push((codec, VideoDecoderBackend::Software));
            }
        }

        tracing::info!(
            target: "codec.lifecycle",
            decoders = ?backends,
            "receiver video decoders selected"
        );

        Self { graphics, backends }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.backends.is_empty()
    }
}

impl IVideoDecoderFactory for NictusVideoDecoderFactory {
    fn get_supported_formats(&self) -> Vec<ISdpVideoFormat> {
        self.backends
            .iter()
            .map(|(codec, _)| (*codec).into())
            .collect()
    }

    fn create(&self, format: &ISdpVideoFormat) -> CodecResult<Box<dyn IVideoDecoder>> {
        let Some((_, backend)) = self
            .backends
            .iter()
            .find(|(codec, _)| *codec == format.codec_id)
            .copied()
        else {
            return Err(ICodecError::Unsupported(
                "requested video decoder codec is unavailable",
            ));
        };

        let graphics =
            matches!(backend, VideoDecoderBackend::D3d11Va).then(|| self.graphics.clone());

        Ok(Box::new(NictusVideoDecoder {
            codec: format.codec_id,
            backend,
            graphics,
            decoder: None,
            output: VecDeque::new(),
        }))
    }
}

struct NictusVideoDecoder {
    codec: VideoCodecId,
    backend: VideoDecoderBackend,
    graphics: Option<Arc<Graphics>>,
    decoder: Option<VideoDecoder>,
    output: VecDeque<DecodedVideoFrame>,
}

impl NictusVideoDecoder {
    fn decoder(&mut self) -> CodecResult<&mut VideoDecoder> {
        if self.decoder.is_none() {
            self.decoder = Some(
                VideoDecoder::new(self.codec, self.backend, self.graphics.clone())
                    .map_err(map_error)?,
            );
        }

        self.decoder
            .as_mut()
            .ok_or(ICodecError::Internal("decoder was not initialized"))
    }
}

impl IVideoDecoder for NictusVideoDecoder {
    fn init(
        &mut self,
        settings: IVideoDecoderSettings,
        _options: IVideoDecoderOptions,
    ) -> CodecResult<()> {
        if settings.ty != self.codec {
            return Err(ICodecError::InvalidArgument(
                "decoder settings use a different codec",
            ));
        }

        let _ = self.decoder()?;
        Ok(())
    }

    fn decode(
        &mut self,
        image: IEncodedImage,
        _missing_frames: bool,
        _render_time_ms: i64,
    ) -> CodecResult<()> {
        if image.ty == crate::codec::VideoFrameType::Key {
            self.output.clear();
        }

        let frames = self
            .decoder()?
            .decode(EncodedVideoFrame {
                data: &image.data,
                rtp_timestamp: image.rtp_timestamp,
                capture_timestamp_us: image.capture_timestamp_us,
            })
            .map_err(map_error)?;
        self.output.extend(frames);
        Ok(())
    }

    fn next_decoded_image(&mut self) -> CodecResult<Option<DecodedVideoFrame>> {
        Ok(self.output.pop_front())
    }

    fn release(&mut self) {
        self.output.clear();
        if let Some(decoder) = self.decoder.as_mut()
            && let Ok(mut frames) = decoder.flush()
        {
            frames.clear();
        }
        self.decoder = None;
    }
}
