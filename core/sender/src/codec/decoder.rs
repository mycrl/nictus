//! FFmpeg D3D11VA video decoder that returns zero-copy D3D11 texture frames.

use std::{ffi::CString, mem::ManuallyDrop, ptr::null_mut, sync::Arc};

use ffmpeg_dev_sys::{
    AV_CODEC_FLAG_LOW_DELAY, AV_FRAME_FLAG_KEY, AV_INPUT_BUFFER_PADDING_SIZE, AV_PKT_FLAG_KEY,
    AVBufferRef, AVCodecContext, AVD3D11VADeviceContext, AVERROR, AVERROR_EOF, AVFrame,
    AVHWDeviceContext,
    AVHWDeviceType::AV_HWDEVICE_TYPE_D3D11VA,
    AVPacket, AVPixelFormat,
    AVPixelFormat::{AV_PIX_FMT_D3D11, AV_PIX_FMT_NONE},
    EAGAIN, av_buffer_ref, av_buffer_unref, av_frame_alloc, av_frame_free, av_frame_unref,
    av_hwdevice_ctx_alloc, av_hwdevice_ctx_init, av_make_q, av_mallocz, av_new_packet,
    av_packet_alloc, av_packet_free, av_packet_unref, avcodec_alloc_context3,
    avcodec_find_decoder_by_name, avcodec_free_context, avcodec_open2, avcodec_receive_frame,
    avcodec_send_packet,
};

use thiserror::Error;
use windows::{Win32::Graphics::Direct3D11::ID3D11Texture2D, core::Interface};

use crate::{
    codec::{VideoDecoderName, VideoPacket},
    graphics::{Graphics, GraphicsError},
    media::{Texture, VideoFrame, VideoFramePayload, VideoFrameType},
};

/// Configuration for one D3D11VA decoder stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoDecoderOptions {
    /// FFmpeg decoder implementation used for the submitted packet stream.
    pub decoder: VideoDecoderName,
    /// Decoded frame width in pixels.
    pub width: u32,
    /// Decoded frame height in pixels.
    pub height: u32,
    /// Optional codec configuration bytes from a container or stream setup.
    ///
    /// Leave this empty when codec headers are repeated in-band, as with the
    /// packet stream emitted by [`super::encoder::VideoEncoder`].
    pub extradata: Option<Arc<[u8]>>,
}

/// Failure while configuring or using a [`VideoDecoder`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum VideoDecoderError {
    /// The decoder hardware device could not be created.
    #[error("failed to create the decoder hardware device")]
    CreateHardwareDevice,
    /// FFmpeg could not initialize the D3D11 device context.
    #[error("failed to initialize the decoder D3D11 device context")]
    InitHardwareDevice,
    /// FFmpeg does not provide a decoder for the requested codec.
    #[error("requested decoder is unavailable")]
    CodecNotFound,
    /// FFmpeg could not allocate a decoder context.
    #[error("failed to allocate the decoder context")]
    CreateContext,
    /// Decoder dimensions must be non-zero even values representable as `i32`.
    #[error("decoder width and height must be non-zero even values")]
    InvalidDimensions,
    /// FFmpeg rejected the decoder configuration.
    #[error("failed to open the decoder")]
    OpenCodec,
    /// FFmpeg could not allocate the decoder packet.
    #[error("failed to allocate the decoder packet")]
    CreatePacket,
    /// FFmpeg could not allocate a decoded frame.
    #[error("failed to allocate a decoded frame")]
    CreateFrame,
    /// The encoded packet was empty or exceeded FFmpeg's packet size limit.
    #[error("encoded packet has an invalid size")]
    InvalidPacket,
    /// FFmpeg could not allocate a packet copy.
    #[error("failed to allocate the decoder packet buffer")]
    CreatePacketBuffer,
    /// FFmpeg rejected the packet.
    #[error("FFmpeg rejected the encoded packet")]
    SendPacket,
    /// FFmpeg failed while receiving a decoded frame.
    #[error("failed to receive a decoded frame")]
    ReceiveFrame,
    /// FFmpeg failed while flushing the decoder.
    #[error("failed to flush the decoder")]
    Flush,
    /// The decoder produced a frame storage format other than D3D11.
    #[error("decoder returned non-D3D11 pixel format {0}")]
    UnsupportedFrameFormat(i32),
    /// The decoded texture could not be wrapped for downstream consumers.
    #[error(transparent)]
    Graphics(#[from] GraphicsError),
}

/// One stateful D3D11VA decoder for a single compressed video stream.
///
/// Decoded frames contain shared D3D11 texture handles on the supplied
/// [`Graphics`] device. Packet timestamps use the encoder's 90 kHz clock.
/// Codec headers may be supplied through
/// [`VideoDecoderOptions::extradata`] or carried in-band. The decoder owns a
/// private FFmpeg context and is not synchronized internally; use `&mut self`
/// or move it to one worker thread.
///
/// ```no_run
/// use std::sync::Arc;
///
/// use nictus_core::{
///     codec::{
///         VideoDecoderName,
///         decoder::{VideoDecoder, VideoDecoderOptions},
///     },
///     graphics::Graphics,
/// };
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let graphics = Arc::new(Graphics::new()?);
/// let mut decoder = VideoDecoder::new(
///     VideoDecoderOptions {
///         decoder: VideoDecoderName::Av1,
///         width: 1920,
///         height: 1080,
///         extradata: None,
///     },
///     graphics,
/// )?;
/// let packet = nictus_core::codec::VideoPacket::new(Vec::new(), 0, true);
/// let frames = decoder.decode(&packet)?;
/// # let _ = frames;
/// # Ok(())
/// # }
/// ```
pub struct VideoDecoder {
    graphics: Arc<Graphics>,
    // These pointers are owned exclusively by this value. `new` initializes
    // them to null before acquiring each resource, and `Drop` cleans up
    // whichever subset exists if construction returns early.
    context: *mut AVCodecContext,
    device: *mut AVBufferRef,
    packet: *mut AVPacket,
    frame: *mut AVFrame,
    width: u32,
    height: u32,
}

// SAFETY: the decoder owns all FFmpeg and D3D11 resources exclusively and
// requires `&mut self` for every operation. It is moved between threads but
// never shared concurrently.
unsafe impl Send for VideoDecoder {}

impl VideoDecoder {
    /// Opens an FFmpeg decoder configured for D3D11VA output.
    ///
    /// The decoder is bound to `graphics`' D3D11 device and retains it for the
    /// decoder's lifetime. Supplied extradata is copied into FFmpeg-owned
    /// memory with the padding required by FFmpeg. No CPU image conversion or
    /// texture download is performed.
    ///
    /// # Errors
    ///
    /// Returns [`VideoDecoderError::InvalidDimensions`] for zero, odd, or
    /// oversized dimensions. Unsupported codec names and FFmpeg or D3D11 setup
    /// failures are returned as their corresponding error variants.
    pub fn new(
        options: VideoDecoderOptions,
        graphics: Arc<Graphics>,
    ) -> Result<Self, VideoDecoderError> {
        if options.width == 0
            || options.height == 0
            || options.width > i32::MAX as u32
            || options.height > i32::MAX as u32
            || !options.width.is_multiple_of(2)
            || !options.height.is_multiple_of(2)
        {
            return Err(VideoDecoderError::InvalidDimensions);
        }

        let decoder_name =
            CString::new(options.decoder.as_str()).expect("built-in decoder names contain no nul");
        let codec = unsafe { avcodec_find_decoder_by_name(decoder_name.as_ptr()) };
        if codec.is_null() {
            return Err(VideoDecoderError::CodecNotFound);
        }

        let mut this = Self {
            graphics,
            context: null_mut(),
            device: null_mut(),
            packet: null_mut(),
            frame: null_mut(),
            width: options.width,
            height: options.height,
        };

        this.device = unsafe { av_hwdevice_ctx_alloc(AV_HWDEVICE_TYPE_D3D11VA) };
        if this.device.is_null() {
            return Err(VideoDecoderError::CreateHardwareDevice);
        }

        // FFmpeg allocates an AVHWDeviceContext behind AVBufferRef::data and
        // stores the backend-specific D3D11 context in its `hwctx` field.
        let device_context = unsafe {
            &mut *((&mut *((&mut *this.device).data as *mut AVHWDeviceContext)).hwctx
                as *mut AVD3D11VADeviceContext)
        };

        device_context.device = this.graphics.retain_device_handle() as *mut _;
        device_context.device_context = this.graphics.retain_context_handle() as *mut _;

        if unsafe { av_hwdevice_ctx_init(this.device) } < 0 {
            return Err(VideoDecoderError::InitHardwareDevice);
        }

        this.context = unsafe { avcodec_alloc_context3(codec) };
        if this.context.is_null() {
            return Err(VideoDecoderError::CreateContext);
        }

        if let Some(extradata) = options.extradata.as_ref().filter(|data| !data.is_empty()) {
            let extradata_size =
                i32::try_from(extradata.len()).map_err(|_| VideoDecoderError::CreateContext)?;

            let size = extradata
                .len()
                .checked_add(AV_INPUT_BUFFER_PADDING_SIZE as usize)
                .ok_or(VideoDecoderError::CreateContext)?;

            let data = unsafe { av_mallocz(size) };
            if data.is_null() {
                return Err(VideoDecoderError::CreateContext);
            }

            unsafe {
                std::ptr::copy_nonoverlapping(extradata.as_ptr(), data.cast(), extradata.len());
                (*this.context).extradata = data.cast();
                (*this.context).extradata_size = extradata_size;
            }
        }

        unsafe {
            let context = &mut *this.context;

            context.width = options.width as i32;
            context.height = options.height as i32;
            context.pkt_timebase = av_make_q(1, 90_000);
            context.time_base = av_make_q(1, 90_000);
            context.thread_count = 1;
            context.flags |= AV_CODEC_FLAG_LOW_DELAY as i32;
            context.get_format = Some(select_d3d11_format);
            context.hw_device_ctx = av_buffer_ref(this.device);

            if context.hw_device_ctx.is_null() {
                return Err(VideoDecoderError::CreateContext);
            }
        }

        if unsafe { avcodec_open2(this.context, codec, null_mut()) } < 0 {
            return Err(VideoDecoderError::OpenCodec);
        }

        this.packet = unsafe { av_packet_alloc() };
        if this.packet.is_null() {
            return Err(VideoDecoderError::CreatePacket);
        }

        this.frame = unsafe { av_frame_alloc() };
        if this.frame.is_null() {
            return Err(VideoDecoderError::CreateFrame);
        }

        Ok(this)
    }

    /// Submits one owned video packet and returns every frame it releases.
    ///
    /// The packet uses the encoder's 90 kHz time base and is copied into a
    /// reusable FFmpeg packet. Decoding may be delayed, so an empty result
    /// does not mean the packet was rejected. Call [`flush`](Self::flush) after
    /// the final packet to retrieve frames still queued by the decoder.
    pub fn decode(&mut self, packet: &VideoPacket) -> Result<Vec<VideoFrame>, VideoDecoderError> {
        let bytes = packet.bytes();
        let size = i32::try_from(bytes.len())
            .ok()
            .filter(|size| *size > 0)
            .ok_or(VideoDecoderError::InvalidPacket)?;

        unsafe {
            av_packet_unref(self.packet);

            if av_new_packet(self.packet, size) < 0 {
                return Err(VideoDecoderError::CreatePacketBuffer);
            }

            let pkt = &mut *self.packet;

            std::ptr::copy_nonoverlapping(bytes.as_ptr(), pkt.data, bytes.len());

            pkt.pts = packet.pts();
            pkt.dts = packet.pts();
            pkt.flags = if packet.is_keyframe() {
                AV_PKT_FLAG_KEY
            } else {
                0
            };
        }

        self.submit(true, false)
    }

    /// Signals end-of-input and returns all frames drained by the decoder.
    pub fn flush(&mut self) -> Result<Vec<VideoFrame>, VideoDecoderError> {
        self.submit(false, true)
    }

    fn submit(
        &mut self,
        has_packet: bool,
        flushing: bool,
    ) -> Result<Vec<VideoFrame>, VideoDecoderError> {
        let mut output = Vec::new();
        let mut packet_pending = has_packet;
        let mut end_sent = false;

        loop {
            if !end_sent {
                let packet = if packet_pending {
                    self.packet
                } else if flushing {
                    null_mut()
                } else {
                    unreachable!()
                };

                let result = unsafe { avcodec_send_packet(self.context, packet) };
                if result == 0 || result == AVERROR_EOF {
                    if packet_pending {
                        unsafe {
                            av_packet_unref(self.packet);
                        }
                        packet_pending = false;
                    }

                    end_sent = true;
                } else if result == AVERROR(EAGAIN) {
                    // FFmpeg requires consumers to drain output before the
                    // same pending input can be accepted. Receive frames first,
                    // then retry the send on the next loop iteration.
                    output.extend(self.receive()?);

                    continue;
                } else {
                    if packet_pending {
                        unsafe {
                            av_packet_unref(self.packet);
                        }
                    }

                    return Err(VideoDecoderError::SendPacket);
                }
            }

            let frames = self.receive()?;
            let eof = frames.is_empty() && flushing;

            output.extend(frames);

            if eof || !flushing {
                break;
            }
        }

        Ok(output)
    }

    fn receive(&mut self) -> Result<Vec<VideoFrame>, VideoDecoderError> {
        let mut output = Vec::new();

        loop {
            // The reusable AVFrame may still hold a reference from the
            // previous successful receive. Release it before FFmpeg writes
            // the next frame into this slot.
            unsafe {
                av_frame_unref(self.frame);
            }

            let result = unsafe { avcodec_receive_frame(self.context, self.frame) };
            if result == 0 {
                output.push(self.decode_frame()?);
                continue;
            }

            if result == AVERROR(EAGAIN) || result == AVERROR_EOF {
                break;
            }

            return Err(VideoDecoderError::ReceiveFrame);
        }

        Ok(output)
    }

    fn decode_frame(&self) -> Result<VideoFrame, VideoDecoderError> {
        let frame = unsafe { &*self.frame };
        let pts = frame.pts.max(0) as u64;

        if frame.format != AV_PIX_FMT_D3D11 as i32 || frame.data[0].is_null() {
            return Err(VideoDecoderError::UnsupportedFrameFormat(frame.format));
        }

        let borrowed =
            ManuallyDrop::new(unsafe { ID3D11Texture2D::from_raw(frame.data[0].cast()) });

        // An AV_PIX_FMT_D3D11 frame stores a borrowed texture pointer in
        // data[0] and the array slice in data[1]. Clone the COM reference so
        // the returned Texture survives the next av_frame_unref on `self.frame`.
        let texture = Arc::new(Texture::from_native(
            self.graphics.clone(),
            (*borrowed).clone(),
        ));

        Ok(VideoFrame {
            ty: if frame.flags & AV_FRAME_FLAG_KEY != 0 {
                VideoFrameType::Key
            } else {
                VideoFrameType::Delta
            },
            width: self.width,
            height: self.height,
            timestamp_us: (u128::from(pts) * 1_000_000 / 90_000).min(u64::MAX as u128) as u64,
            rtp_timestamp: pts as u32,
            payload: VideoFramePayload::D3D11Texture {
                texture,
                array_index: frame.data[1] as usize as u32,
            },
        })
    }
}

impl Drop for VideoDecoder {
    fn drop(&mut self) {
        // Fields are raw FFmpeg allocations rather than Rust owners. Drop the
        // codec context first, then frames/packets, and release the device
        // context last so no child object can reference a freed device.
        unsafe {
            if !self.context.is_null() {
                avcodec_free_context(&mut self.context);
            }

            if !self.frame.is_null() {
                av_frame_free(&mut self.frame);
            }

            if !self.packet.is_null() {
                av_packet_free(&mut self.packet);
            }

            if !self.device.is_null() {
                av_buffer_unref(&mut self.device);
            }
        }
    }
}

// FFmpeg calls this while negotiating output formats. Report only
// AV_PIX_FMT_D3D11 so an unsupported decoder fails instead of silently
// producing a software frame that would require a later upload.
unsafe extern "C" fn select_d3d11_format(
    _context: *mut AVCodecContext,
    formats: *const AVPixelFormat,
) -> AVPixelFormat {
    let mut format = formats;

    while !format.is_null() {
        let current = unsafe { *format };

        if current == AV_PIX_FMT_NONE {
            break;
        }

        if current == AV_PIX_FMT_D3D11 {
            return current;
        }

        format = unsafe { format.add(1) };
    }

    AV_PIX_FMT_NONE
}
