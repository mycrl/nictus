//! One in-memory source-to-AV1-to-decoded-frame round trip.

use std::{
    collections::VecDeque,
    ffi::{CString, c_int},
    path::Path,
    ptr::null_mut,
    sync::Arc,
    task::Poll,
};

use anyhow::{Context, Result, anyhow, bail};
use ffmpeg_dev_sys::{
    AV_PKT_FLAG_KEY,
    AVCodecID::{AV_CODEC_ID_AV1, AV_CODEC_ID_H264, AV_CODEC_ID_HEVC},
    AVERROR_EOF, AVFormatContext,
    AVMediaType::AVMEDIA_TYPE_VIDEO,
    AVPacket, AVRational, av_find_best_stream, av_make_q, av_packet_alloc, av_packet_free,
    av_packet_unref, av_read_frame, av_rescale_q, avformat_close_input, avformat_find_stream_info,
    avformat_open_input,
};

use nictus_core::{
    codec::{
        VideoCodec, VideoCodecId, VideoPacket,
        decoder::{VideoDecoder, VideoDecoderOptions},
        encoder::{VideoEncoder, VideoEncoderOptions},
    },
    graphics::Graphics,
    media::{FrameBuffer, VideoFrame, VideoFramePayload, VideoFrameType},
};

/// Frame-rate and compression settings for a temporary video round trip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoRoundTripOptions {
    /// AV1 NVENC target bitrate in bits per second.
    pub bitrate: u32,
    /// Overrides the source stream frame rate when present.
    pub fps: Option<u8>,
    /// Retains normalized source luminance for supervised training.
    ///
    /// Validation can disable this to avoid downloading the source texture
    /// because it only renders the compressed and enhanced frames.
    pub include_original: bool,
}

/// One original frame paired with its AV1-compressed and decoded luma.
pub struct RoundTripFrame {
    /// Zero-based source frame index.
    pub frame_id: u64,
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Source presentation timestamp in microseconds.
    pub presentation_time_us: u64,
    /// Normalized source luminance retained when requested by the round trip.
    pub original: Option<Arc<[f32]>>,
    /// Normalized luminance decoded from the temporary AV1 stream.
    pub compressed: Arc<[f32]>,
}

/// Counts returned after a round trip stops at EOF or caller request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoRunSummary {
    /// Number of compressed frames delivered to the callback.
    pub frames: u64,
    /// Whether the callback requested an early stop.
    pub stopped_early: bool,
}

/// Owns FFmpeg demuxing and the D3D11 source, encoder, and compressed decoder.
pub struct VideoRoundTrip {
    demuxer: InputDemuxer,
    source_decoder: VideoDecoder,
    encoder: VideoEncoder,
    compressed_decoder: VideoDecoder,
    _graphics: Arc<Graphics>,
    pending_originals: VecDeque<PendingOriginal>,
    width: u32,
    height: u32,
    fps: u8,
    next_frame_id: u64,
    include_original: bool,
}

struct PendingOriginal {
    frame_id: u64,
    presentation_time_us: u64,
    pixels: Option<Arc<[f32]>>,
}

impl VideoRoundTrip {
    /// Opens a source video and creates an NVIDIA D3D11 AV1 round trip.
    ///
    /// The source may be AV1, AVC, or HEVC. Its encoded packets stay in memory;
    /// no temporary bitstream is written to disk.
    pub fn open(input: &Path, options: VideoRoundTripOptions) -> Result<Self> {
        if options.bitrate == 0 {
            bail!("temporary AV1 bitrate must be positive");
        }

        let demuxer = InputDemuxer::open(input)?;
        let fps = options.fps.or_else(|| demuxer.frame_rate()).unwrap_or(60);

        if fps == 0 {
            bail!("video frame rate must be positive");
        }

        let width = demuxer.width;
        let height = demuxer.height;
        let graphics = create_nvidia_graphics()?;
        let source_decoder = VideoDecoder::new(
            VideoDecoderOptions {
                decoder: demuxer.codec.decoder_name(),
                width,
                height,
                extradata: demuxer.extradata.clone(),
            },
            graphics.clone(),
        )?;

        let encoder = VideoEncoder::new(
            VideoEncoderOptions {
                codec: VideoCodec::Nvidia(VideoCodecId::AV1),
                width,
                height,
                fps,
                bitrate: options.bitrate,
                max_bitrate: options.bitrate,
                min_bitrate: options.bitrate,
            },
            graphics.clone(),
        )?;

        let compressed_decoder = VideoDecoder::new(
            VideoDecoderOptions {
                decoder: VideoCodecId::AV1.decoder_name(),
                width,
                height,
                extradata: None,
            },
            graphics.clone(),
        )?;

        Ok(Self {
            demuxer,
            source_decoder,
            encoder,
            compressed_decoder,
            _graphics: graphics,
            pending_originals: VecDeque::new(),
            width,
            height,
            fps,
            next_frame_id: 0,
            include_original: options.include_original,
        })
    }

    /// Returns the width of every round-trip frame.
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Returns the height of every round-trip frame.
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// Returns the frame rate used for temporary AV1 allocation.
    pub const fn fps(&self) -> u8 {
        self.fps
    }

    /// Runs until EOF or until `on_frame` returns `Ok(false)`.
    ///
    /// The callback is invoked synchronously for each source/compressed pair,
    /// so returning from it provides backpressure to the encoder and decoder.
    pub fn run<F>(&mut self, mut on_frame: F) -> Result<VideoRunSummary>
    where
        F: FnMut(RoundTripFrame) -> Result<bool>,
    {
        let mut frames = 0;

        while let Some(packet) = self.demuxer.next_packet()? {
            for frame in self.source_decoder.decode(&packet)? {
                if !self.process_original(frame, &mut on_frame, &mut frames)? {
                    return Ok(VideoRunSummary {
                        frames,
                        stopped_early: true,
                    });
                }
            }
        }

        for frame in self.source_decoder.flush()? {
            if !self.process_original(frame, &mut on_frame, &mut frames)? {
                return Ok(VideoRunSummary {
                    frames,
                    stopped_early: true,
                });
            }
        }

        self.encoder.flush()?;

        if !self.drain_encoder(&mut on_frame, &mut frames)? {
            return Ok(VideoRunSummary {
                frames,
                stopped_early: true,
            });
        }

        for frame in self.compressed_decoder.flush()? {
            if !self.deliver_compressed(frame, &mut on_frame, &mut frames)? {
                return Ok(VideoRunSummary {
                    frames,
                    stopped_early: true,
                });
            }
        }

        if let Some(original) = self.pending_originals.front() {
            bail!("AV1 round trip did not return frame {}", original.frame_id);
        }

        Ok(VideoRunSummary {
            frames,
            stopped_early: false,
        })
    }

    fn process_original<F>(
        &mut self,
        mut frame: VideoFrame,
        on_frame: &mut F,
        delivered: &mut u64,
    ) -> Result<bool>
    where
        F: FnMut(RoundTripFrame) -> Result<bool>,
    {
        let presentation_time_us = frame.timestamp_us;
        let original = if self.include_original {
            Some(download_luma(&frame, self.width, self.height)?)
        } else {
            None
        };

        let frame_id = self.next_frame_id;
        let timestamp_us = u128::from(frame_id)
            .saturating_mul(1_000_000)
            .checked_div(u128::from(self.fps))
            .unwrap_or(0)
            .min(u64::MAX as u128) as u64;

        self.next_frame_id += 1;
        self.pending_originals.push_back(PendingOriginal {
            frame_id,
            presentation_time_us,
            pixels: original,
        });

        frame.ty = if frame_id == 0 {
            VideoFrameType::Key
        } else {
            VideoFrameType::Delta
        };

        frame.timestamp_us = timestamp_us;
        frame.rtp_timestamp = (timestamp_us * 90 / 1_000) as u32;

        if self.encoder.encode(frame)?.is_pending() {
            bail!("AV1 NVENC rejected an input frame because its queue was full");
        }

        self.drain_encoder(on_frame, delivered)
    }

    fn drain_encoder<F>(&mut self, on_frame: &mut F, delivered: &mut u64) -> Result<bool>
    where
        F: FnMut(RoundTripFrame) -> Result<bool>,
    {
        loop {
            let packet = match self.encoder.next_packet()? {
                Poll::Ready(packet) => packet.to_video_packet(),
                Poll::Pending => return Ok(true),
            };

            for frame in self.compressed_decoder.decode(&packet)? {
                if !self.deliver_compressed(frame, on_frame, delivered)? {
                    return Ok(false);
                }
            }
        }
    }

    fn deliver_compressed<F>(
        &mut self,
        frame: VideoFrame,
        on_frame: &mut F,
        delivered: &mut u64,
    ) -> Result<bool>
    where
        F: FnMut(RoundTripFrame) -> Result<bool>,
    {
        let compressed = download_luma(&frame, self.width, self.height)?;
        let original = self
            .pending_originals
            .pop_front()
            .ok_or_else(|| anyhow!("AV1 decoder returned an unpaired frame"))?;

        let round_trip = RoundTripFrame {
            frame_id: original.frame_id,
            width: self.width,
            height: self.height,
            presentation_time_us: original.presentation_time_us,
            original: original.pixels,
            compressed,
        };

        *delivered += 1;

        on_frame(round_trip)
    }
}

fn create_nvidia_graphics() -> Result<Arc<Graphics>> {
    for adapter in Graphics::available_adapters()? {
        if !adapter.software && adapter.name.to_ascii_lowercase().contains("nvidia") {
            return Ok(Arc::new(Graphics::new_for_adapter(adapter.luid)?));
        }
    }

    bail!("no NVIDIA D3D11 adapter is available")
}

fn download_luma(frame: &VideoFrame, width: u32, height: u32) -> Result<Arc<[f32]>> {
    let VideoFramePayload::D3D11Texture { texture, .. } = &frame.payload else {
        bail!("video frame is not backed by a D3D11 texture");
    };

    let buffer = texture.to_buffer(width, height)?;

    Ok(extract_luma(&buffer))
}

fn extract_luma(buffer: &FrameBuffer) -> Arc<[f32]> {
    let width = buffer.width as usize;
    let height = buffer.height as usize;
    let pitch = buffer.row_pitch as usize;
    let mut pixels = Vec::with_capacity(width * height);

    for row in 0..height {
        let start = row * pitch;
        pixels.extend(
            buffer.data[start..start + width]
                .iter()
                .map(|pixel| f32::from(*pixel) / 255.0),
        );
    }

    pixels.into()
}

struct InputDemuxer {
    format: *mut AVFormatContext,
    packet: *mut AVPacket,
    stream_index: i32,
    time_base: AVRational,
    codec: VideoCodecId,
    width: u32,
    height: u32,
    extradata: Option<Arc<[u8]>>,
    frame_rate: Option<u8>,
}

impl InputDemuxer {
    fn open(path: &Path) -> Result<Self> {
        let path_string = path
            .to_str()
            .context("input video path is not valid UTF-8")?;

        let path = CString::new(path_string)?;
        let mut format = null_mut();
        let result =
            unsafe { avformat_open_input(&mut format, path.as_ptr(), null_mut(), null_mut()) };

        if result < 0 {
            return Err(ffmpeg_error("open input video", result));
        }

        let result = unsafe { avformat_find_stream_info(format, null_mut()) };
        if result < 0 {
            unsafe {
                avformat_close_input(&mut format);
            }

            return Err(ffmpeg_error("read input video stream information", result));
        }

        let stream_index =
            unsafe { av_find_best_stream(format, AVMEDIA_TYPE_VIDEO, -1, -1, null_mut(), 0) };
        if stream_index < 0 {
            unsafe {
                avformat_close_input(&mut format);
            }

            return Err(ffmpeg_error("find the input video stream", stream_index));
        }

        let stream = unsafe { *(*format).streams.add(stream_index as usize) };
        let parameters = unsafe { &*(*stream).codecpar };
        let codec = match parameters.codec_id {
            AV_CODEC_ID_AV1 => VideoCodecId::AV1,
            AV_CODEC_ID_H264 => VideoCodecId::AVC,
            AV_CODEC_ID_HEVC => VideoCodecId::HEVC,
            other => {
                unsafe {
                    avformat_close_input(&mut format);
                }

                bail!("unsupported input video codec {other:?}; expected AV1, AVC, or HEVC");
            }
        };

        let width = u32::try_from(parameters.width)
            .ok()
            .filter(|width| *width > 0);

        let height = u32::try_from(parameters.height)
            .ok()
            .filter(|height| *height > 0);

        let Some((width, height)) = width.zip(height) else {
            unsafe {
                avformat_close_input(&mut format);
            }

            bail!(
                "input video has invalid dimensions {}x{}",
                parameters.width,
                parameters.height
            );
        };

        let extradata = if !parameters.extradata.is_null() && parameters.extradata_size > 0 {
            let bytes = unsafe {
                std::slice::from_raw_parts(parameters.extradata, parameters.extradata_size as usize)
            };
            Some(bytes.to_vec().into())
        } else {
            None
        };

        let packet = unsafe { av_packet_alloc() };
        if packet.is_null() {
            unsafe {
                avformat_close_input(&mut format);
            }

            bail!("failed to allocate input demux packet");
        }

        let frame_rate = stream_frame_rate(unsafe { (*stream).avg_frame_rate }, unsafe {
            (*stream).r_frame_rate
        });

        Ok(Self {
            format,
            packet,
            stream_index,
            time_base: unsafe { (*stream).time_base },
            codec,
            width,
            height,
            extradata,
            frame_rate,
        })
    }

    fn frame_rate(&self) -> Option<u8> {
        self.frame_rate
    }

    fn next_packet(&mut self) -> Result<Option<VideoPacket>> {
        loop {
            let result = unsafe { av_read_frame(self.format, self.packet) };

            if result == AVERROR_EOF {
                return Ok(None);
            }

            if result < 0 {
                return Err(ffmpeg_error("read input video packet", result));
            }

            let packet = unsafe { &*self.packet };
            if packet.stream_index != self.stream_index {
                unsafe {
                    av_packet_unref(self.packet);
                }
                continue;
            }

            if packet.size <= 0 || packet.data.is_null() {
                unsafe {
                    av_packet_unref(self.packet);
                }
                bail!("input video packet is empty");
            }

            let data =
                unsafe { std::slice::from_raw_parts(packet.data, packet.size as usize) }.to_vec();
            let raw_pts = if packet.pts < 0 {
                packet.dts
            } else {
                packet.pts
            };

            let pts = unsafe { av_rescale_q(raw_pts, self.time_base, av_make_q(1, 90_000)) };
            let keyframe = packet.flags & AV_PKT_FLAG_KEY != 0;
            unsafe {
                av_packet_unref(self.packet);
            }

            return Ok(Some(VideoPacket::new(data, pts, keyframe)));
        }
    }
}

impl Drop for InputDemuxer {
    fn drop(&mut self) {
        unsafe {
            if !self.packet.is_null() {
                av_packet_free(&mut self.packet);
            }
            
            avformat_close_input(&mut self.format);
        }
    }
}

fn stream_frame_rate(average: AVRational, nominal: AVRational) -> Option<u8> {
    [average, nominal].into_iter().find_map(|rate| {
        if rate.num <= 0 || rate.den <= 0 {
            return None;
        }

        let fps = (f64::from(rate.num) / f64::from(rate.den)).round();

        (fps.is_finite() && (1.0..=240.0).contains(&fps)).then_some(fps as u8)
    })
}

fn ffmpeg_error(action: &str, code: c_int) -> anyhow::Error {
    anyhow!("{action} failed with FFmpeg error {code}")
}
