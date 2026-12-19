//! FFmpeg video decoders backed by shared D3D11 or system-memory frames.

use std::{ffi::c_void, ptr::null_mut, slice, sync::Arc};

use ffmpeg_sys_next::{
    AV_CODEC_FLAG_LOW_DELAY, AV_CODEC_FLAG2_FAST, AVBufferRef, AVCodecContext,
    AVD3D11VADeviceContext, AVERROR, AVERROR_EOF, AVFrame, AVHWDeviceContext,
    AVHWDeviceType::AV_HWDEVICE_TYPE_D3D11VA,
    AVPacket,
    AVPixelFormat::{AV_PIX_FMT_D3D11, AV_PIX_FMT_NONE, AV_PIX_FMT_YUV420P, AV_PIX_FMT_YUVJ420P},
    av_buffer_ref, av_buffer_unref, av_frame_alloc, av_frame_free, av_frame_unref,
    av_hwdevice_ctx_alloc, av_hwdevice_ctx_init, av_make_q, av_new_packet, av_packet_alloc,
    av_packet_free, av_packet_unref, avcodec_alloc_context3, avcodec_find_decoder_by_name,
    avcodec_flush_buffers, avcodec_free_context, avcodec_open2, avcodec_receive_frame,
    avcodec_send_packet,
};
use thiserror::Error;
use windows::{
    Win32::Graphics::{
        Direct3D11::{D3D11_BIND_SHADER_RESOURCE, D3D11_TEXTURE2D_DESC, ID3D11Texture2D},
        Dxgi::Common::DXGI_FORMAT_NV12,
    },
    core::Interface,
};

use crate::{
    codec::{DecodedVideoFrame, DecodedVideoFramePayload, FrameTimestampTracker, VideoCodecId},
    graphics::{Graphics, Texture, TextureDesc, TextureFormat, TextureStorage},
};
use private::DecoderBackend;

/// Failure while configuring or using a video decoder.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum VideoDecoderError {
    /// The requested FFmpeg decoder is unavailable.
    #[error("requested video decoder is unavailable")]
    CodecNotFound,
    /// FFmpeg could not create a decoder context.
    #[error("failed to create the video decoder context")]
    CreateContext,
    /// FFmpeg could not create the D3D11 hardware-device context.
    #[error("failed to initialize the D3D11 decoder device")]
    InitHardwareDevice,
    /// FFmpeg could not open the decoder.
    #[error("failed to open the video decoder")]
    OpenCodec,
    /// FFmpeg could not allocate its packet or frame.
    #[error("failed to allocate decoder buffers")]
    CreateBuffer,
    /// FFmpeg rejected or could not accept compressed input.
    #[error("failed to submit a compressed video frame")]
    SendPacket,
    /// The decoder still has output waiting to be drained.
    #[error("video decoder requires output to be drained before another packet")]
    Busy,
    /// FFmpeg failed while reading a decoded frame.
    #[error("failed to receive a decoded video frame")]
    ReceiveFrame,
    /// The decoder produced an unsupported pixel format.
    #[error("decoder produced an unsupported pixel format")]
    UnsupportedPixelFormat,
    /// The decoder produced a frame without a resource.
    #[error("decoder returned an invalid D3D11 frame")]
    InvalidFrame,
}

/// One compressed frame submitted to a [`VideoDecoder`].
pub struct EncodedVideoFrame<'a> {
    /// Compressed codec payload.
    pub data: &'a [u8],
    /// RTP timestamp using the 90 kHz video clock.
    pub rtp_timestamp: u32,
    /// Sender capture timestamp in microseconds.
    pub capture_timestamp_us: i64,
}

/// Selects how a decoder stores decoded frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoDecoderBackend {
    /// FFmpeg D3D11VA decoding into a shared D3D11 device.
    D3d11Va,
    /// CPU decoding into I420 system memory.
    Software,
}

/// Creates one stateful decoder for a single video stream.
pub struct VideoDecoder {
    codec: VideoCodecId,
    backend: DecoderBackend,
}

impl VideoDecoder {
    /// Opens a decoder for `codec`.
    ///
    /// The D3D11VA backend shares the supplied device with the presentation
    /// layer. The software backend stores frames as tightly packed I420 data.
    ///
    /// ```no_run
    /// use std::sync::Arc;
    ///
    /// use nictus_core::{
    ///     codec::{VideoCodecId, decoder::{VideoDecoder, VideoDecoderBackend}},
    ///     graphics::Graphics,
    /// };
    ///
    /// fn open() -> Result<(), Box<dyn std::error::Error>> {
    ///     let graphics = Arc::new(Graphics::new()?);
    ///     let decoder = VideoDecoder::new(
    ///         VideoCodecId::AVC,
    ///         VideoDecoderBackend::D3d11Va,
    ///         Some(graphics),
    ///     )?;
    ///     assert!(decoder.is_hardware_accelerated());
    ///     Ok(())
    /// }
    /// ```
    pub fn new(
        codec: VideoCodecId,
        backend: VideoDecoderBackend,
        graphics: Option<Arc<Graphics>>,
    ) -> Result<Self, VideoDecoderError> {
        let backend = match backend {
            VideoDecoderBackend::D3d11Va => {
                let graphics = graphics.ok_or(VideoDecoderError::InitHardwareDevice)?;

                DecoderBackend::D3d11(parking_lot::Mutex::new(private::FfmpegDecoder::new(
                    codec,
                    Some(graphics),
                )?))
            }
            VideoDecoderBackend::Software => DecoderBackend::Software(parking_lot::Mutex::new(
                private::FfmpegDecoder::new(codec, None)?,
            )),
        };

        Ok(Self { codec, backend })
    }

    /// Returns the codec decoded by this instance.
    pub fn codec(&self) -> VideoCodecId {
        self.codec
    }

    /// Submits one compressed frame and drains all immediately available output.
    ///
    /// ```no_run
    /// use nictus_core::codec::{
    ///     VideoCodecId,
    ///     decoder::{EncodedVideoFrame, VideoDecoder, VideoDecoderBackend},
    /// };
    ///
    /// fn decode(
    ///     decoder: &mut VideoDecoder,
    ///     bitstream: &[u8],
    /// ) -> Result<(), Box<dyn std::error::Error>> {
    ///     let frames = decoder.decode(EncodedVideoFrame {
    ///         data: bitstream,
    ///         rtp_timestamp: 90_000,
    ///         capture_timestamp_us: 1_000_000,
    ///     })?;
    ///     for _frame in frames {
    ///         // Present or retain the DecodedVideoFrame.
    ///     }
    ///     Ok(())
    /// }
    /// ```
    pub fn decode(
        &mut self,
        frame: EncodedVideoFrame<'_>,
    ) -> Result<Vec<DecodedVideoFrame>, VideoDecoderError> {
        match &mut self.backend {
            DecoderBackend::D3d11(decoder) => {
                let decoder = decoder.get_mut();
                decoder.submit(frame)?;
                decoder.drain()
            }
            DecoderBackend::Software(decoder) => {
                let decoder = decoder.get_mut();
                decoder.submit(frame)?;
                decoder.drain()
            }
        }
    }

    /// Flushes delayed decoder output.
    pub fn flush(&mut self) -> Result<Vec<DecodedVideoFrame>, VideoDecoderError> {
        match &mut self.backend {
            DecoderBackend::D3d11(decoder) => {
                let decoder = decoder.get_mut();
                decoder.flush()
            }
            DecoderBackend::Software(decoder) => {
                let decoder = decoder.get_mut();
                decoder.flush()
            }
        }
    }

    /// Returns whether this backend uses hardware acceleration.
    pub fn is_hardware_accelerated(&self) -> bool {
        matches!(self.backend, DecoderBackend::D3d11(_))
    }
}

mod private {
    use super::*;

    pub(super) enum DecoderBackend {
        D3d11(parking_lot::Mutex<FfmpegDecoder>),
        Software(parking_lot::Mutex<FfmpegDecoder>),
    }

    pub(super) struct FfmpegDecoder {
        context: *mut AVCodecContext,
        device: *mut AVBufferRef,
        packet: *mut AVPacket,
        graphics: Option<Arc<Graphics>>,
        timestamps: FrameTimestampTracker,
        flushed: bool,
    }

    unsafe impl Send for FfmpegDecoder {}

    impl FfmpegDecoder {
        pub(super) fn new(
            codec: VideoCodecId,
            graphics: Option<Arc<Graphics>>,
        ) -> Result<Self, VideoDecoderError> {
            let name = match codec {
                VideoCodecId::AVC => c"h264",
                VideoCodecId::HEVC => c"hevc",
                VideoCodecId::AV1 => c"av1",
            };
            let codec = unsafe { avcodec_find_decoder_by_name(name.as_ptr()) };
            if codec.is_null() {
                return Err(VideoDecoderError::CodecNotFound);
            }

            let mut this = Self {
                context: null_mut(),
                device: null_mut(),
                packet: null_mut(),
                graphics,
                timestamps: FrameTimestampTracker::new(),
                flushed: false,
            };

            if let Some(graphics) = &this.graphics {
                this.device = unsafe { av_hwdevice_ctx_alloc(AV_HWDEVICE_TYPE_D3D11VA) };
                if this.device.is_null() {
                    return Err(VideoDecoderError::InitHardwareDevice);
                }

                let device = unsafe {
                    &mut *((&mut *((&mut *this.device).data as *mut AVHWDeviceContext)).hwctx
                        as *mut AVD3D11VADeviceContext)
                };
                device.device = graphics.retain_device_handle().cast();
                device.device_context = graphics.retain_context_handle().cast();
                device.BindFlags |= D3D11_BIND_SHADER_RESOURCE.0 as u32;

                if unsafe { av_hwdevice_ctx_init(this.device) } < 0 {
                    return Err(VideoDecoderError::InitHardwareDevice);
                }
            }

            this.context = unsafe { avcodec_alloc_context3(codec) };
            if this.context.is_null() {
                return Err(VideoDecoderError::CreateContext);
            }

            let context = unsafe { &mut *this.context };
            context.max_b_frames = 0;
            context.flags |= AV_CODEC_FLAG_LOW_DELAY as i32;
            context.flags2 |= AV_CODEC_FLAG2_FAST;
            context.thread_count = 1;
            context.time_base = unsafe { av_make_q(1, 90_000) };

            if !this.device.is_null() {
                context.pix_fmt = AV_PIX_FMT_D3D11;
                context.get_format = Some(select_d3d11);
                context.hw_device_ctx = unsafe { av_buffer_ref(this.device) };

                if context.hw_device_ctx.is_null() {
                    return Err(VideoDecoderError::InitHardwareDevice);
                }
            }

            if unsafe { avcodec_open2(this.context, codec, null_mut()) } < 0 {
                return Err(VideoDecoderError::OpenCodec);
            }

            this.packet = unsafe { av_packet_alloc() };
            if this.packet.is_null() {
                return Err(VideoDecoderError::CreateBuffer);
            }

            Ok(this)
        }

        pub(super) fn submit(
            &mut self,
            frame: EncodedVideoFrame<'_>,
        ) -> Result<(), VideoDecoderError> {
            if frame.data.is_empty() || frame.data.len() > i32::MAX as usize {
                return Err(VideoDecoderError::SendPacket);
            }

            if self.flushed {
                unsafe {
                    avcodec_flush_buffers(self.context);
                }
                self.flushed = false;
            }

            unsafe {
                av_packet_unref(self.packet);
            }

            if unsafe { av_new_packet(self.packet, frame.data.len() as i32) } < 0 {
                return Err(VideoDecoderError::SendPacket);
            }

            unsafe {
                std::ptr::copy_nonoverlapping(
                    frame.data.as_ptr(),
                    (*self.packet).data,
                    frame.data.len(),
                );
                (*self.packet).pts = i64::from(frame.rtp_timestamp);
                (*self.packet).dts = i64::from(frame.rtp_timestamp);
                (*self.packet).stream_index = 0;
            }

            let status = unsafe { avcodec_send_packet(self.context, self.packet) };
            unsafe {
                av_packet_unref(self.packet);
            }

            if status == AVERROR(ffmpeg_sys_next::EAGAIN) {
                return Err(VideoDecoderError::Busy);
            }
            if status < 0 && status != AVERROR_EOF {
                return Err(VideoDecoderError::SendPacket);
            }

            self.timestamps.insert(
                i64::from(frame.rtp_timestamp),
                frame.rtp_timestamp,
                frame.capture_timestamp_us,
            );

            Ok(())
        }

        pub(super) fn drain(&mut self) -> Result<Vec<DecodedVideoFrame>, VideoDecoderError> {
            let mut frames = Vec::new();

            loop {
                let frame = unsafe { av_frame_alloc() };
                if frame.is_null() {
                    return Err(VideoDecoderError::CreateBuffer);
                }

                let status = unsafe { avcodec_receive_frame(self.context, frame) };
                if status == AVERROR(ffmpeg_sys_next::EAGAIN) || status == AVERROR_EOF {
                    free_frame(frame);
                    break;
                }

                if status < 0 {
                    free_frame(frame);
                    return Err(VideoDecoderError::ReceiveFrame);
                }

                let decoded = self.frame_from_ffmpeg(frame)?;
                frames.push(decoded);
            }

            Ok(frames)
        }

        pub(super) fn flush(&mut self) -> Result<Vec<DecodedVideoFrame>, VideoDecoderError> {
            if unsafe { avcodec_send_packet(self.context, null_mut()) } < 0 {
                return Err(VideoDecoderError::SendPacket);
            }
            self.flushed = true;
            self.drain()
        }

        fn frame_from_ffmpeg(
            &mut self,
            frame: *mut AVFrame,
        ) -> Result<DecodedVideoFrame, VideoDecoderError> {
            let raw = unsafe { &*frame };
            let width = raw.width.max(0) as u32;
            let height = raw.height.max(0) as u32;
            if width == 0 || height == 0 {
                free_frame(frame);
                return Err(VideoDecoderError::InvalidFrame);
            }

            let pts = raw.best_effort_timestamp;
            let (rtp_timestamp, capture_timestamp_us) = self.timestamps.resolve(pts);

            let payload = if raw.format == AV_PIX_FMT_D3D11 as i32 {
                let Some(graphics) = self.graphics.clone() else {
                    free_frame(frame);
                    return Err(VideoDecoderError::InvalidFrame);
                };
                if raw.data[0].is_null() {
                    free_frame(frame);
                    return Err(VideoDecoderError::InvalidFrame);
                }

                let raw_texture = raw.data[0].cast::<c_void>();
                let Some(texture) =
                    (unsafe { ID3D11Texture2D::from_raw_borrowed(&raw_texture) }).cloned()
                else {
                    free_frame(frame);
                    return Err(VideoDecoderError::InvalidFrame);
                };
                let mut description = D3D11_TEXTURE2D_DESC::default();
                unsafe {
                    texture.GetDesc(&mut description);
                }
                if description.Format != DXGI_FORMAT_NV12 {
                    free_frame(frame);
                    return Err(VideoDecoderError::UnsupportedPixelFormat);
                }

                let array_index = raw.data[1] as usize as u32;
                let storage = Arc::new(DecodedTextureStorage {
                    texture,
                    graphics,
                    desc: TextureDesc {
                        width,
                        height,
                        array_index,
                        array_layers: description.ArraySize,
                        format: TextureFormat::NV12,
                    },
                    _lease: AvFrameLease(frame),
                });

                DecodedVideoFramePayload::D3D11(Texture::from_storage(storage))
            } else if raw.format == AV_PIX_FMT_YUV420P as i32
                || raw.format == AV_PIX_FMT_YUVJ420P as i32
            {
                let (data, strides) = match pack_i420(raw) {
                    Ok(frame) => frame,
                    Err(error) => {
                        free_frame(frame);
                        return Err(error);
                    }
                };
                free_frame(frame);
                DecodedVideoFramePayload::Software {
                    data: Arc::from(data.into_boxed_slice()),
                    strides,
                }
            } else {
                free_frame(frame);
                return Err(VideoDecoderError::UnsupportedPixelFormat);
            };

            Ok(DecodedVideoFrame {
                width,
                height,
                timestamp_us: capture_timestamp_us.max(0) as u64,
                rtp_timestamp,
                payload,
            })
        }
    }

    impl Drop for FfmpegDecoder {
        fn drop(&mut self) {
            if !self.packet.is_null() {
                unsafe {
                    av_packet_free(&mut self.packet);
                }
            }
            if !self.context.is_null() {
                unsafe {
                    avcodec_free_context(&mut self.context);
                }
            }
            if !self.device.is_null() {
                unsafe {
                    av_buffer_unref(&mut self.device);
                }
            }
        }
    }

    struct AvFrameLease(*mut AVFrame);

    struct DecodedTextureStorage {
        // The native reference is released before the FFmpeg frame lease.
        texture: ID3D11Texture2D,
        graphics: Arc<Graphics>,
        desc: TextureDesc,
        _lease: AvFrameLease,
    }

    impl TextureStorage for DecodedTextureStorage {
        fn graphics(&self) -> &Arc<Graphics> {
            &self.graphics
        }

        fn as_raw(&self) -> &ID3D11Texture2D {
            &self.texture
        }

        fn desc(&self) -> TextureDesc {
            self.desc
        }
    }

    unsafe impl Send for AvFrameLease {}
    unsafe impl Sync for AvFrameLease {}

    impl Drop for AvFrameLease {
        fn drop(&mut self) {
            unsafe {
                av_frame_unref(self.0);
                av_frame_free(&mut self.0);
            }
        }
    }

    unsafe extern "C" fn select_d3d11(
        _context: *mut AVCodecContext,
        formats: *const ffmpeg_sys_next::AVPixelFormat,
    ) -> ffmpeg_sys_next::AVPixelFormat {
        if formats.is_null() {
            return AV_PIX_FMT_NONE;
        }

        let mut current = formats;
        while unsafe { *current } != AV_PIX_FMT_NONE {
            if unsafe { *current } == AV_PIX_FMT_D3D11 {
                return AV_PIX_FMT_D3D11;
            }
            current = unsafe { current.add(1) };
        }

        AV_PIX_FMT_NONE
    }

    fn pack_i420(frame: &AVFrame) -> Result<(Vec<u8>, [u32; 3]), VideoDecoderError> {
        let width = frame.width.max(0) as usize;
        let height = frame.height.max(0) as usize;
        let chroma_width = width.div_ceil(2);
        let chroma_height = height.div_ceil(2);
        let rows = [height, chroma_height, chroma_height];
        let row_bytes = [width, chroma_width, chroma_width];
        let strides = [width as u32, chroma_width as u32, chroma_width as u32];

        let mut output = Vec::with_capacity(width * height + chroma_width * chroma_height * 2);
        for plane in 0..3 {
            let source = frame.data[plane];
            let line_size = frame.linesize[plane].max(0) as usize;
            if source.is_null() || line_size < row_bytes[plane] {
                return Err(VideoDecoderError::InvalidFrame);
            }

            for row in 0..rows[plane] {
                let start = unsafe { source.add(row * line_size) };
                output.extend_from_slice(unsafe { slice::from_raw_parts(start, row_bytes[plane]) });
            }
        }

        Ok((output, strides))
    }

    fn free_frame(frame: *mut AVFrame) {
        let mut frame = frame;
        unsafe {
            av_frame_free(&mut frame);
        }
    }
}
