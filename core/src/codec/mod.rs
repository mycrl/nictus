//! Shared media frames and low-latency video encoding/decoding for D3D11
//! textures and system memory.
//!
//! Hardware encoding accepts NV12 [`Texture`] surfaces from [`crate::graphics`].
//! Software encoding accepts a shared YUV420P byte buffer with explicit row
//! strides or downloads a D3D11 texture into I420 through
//! [`crate::convert::video`]. This module never performs direct D3D11 COM
//! operations.
//!
//! Runtime probing opens a short-lived encoder context for each candidate.
//! Hardware compatibility is therefore validated on the shared `Graphics`
//! device instead of relying only on FFmpeg's registered codec list. The module
//! targets Windows.
//!
//! [`VideoCodec::Nvidia`] and [`VideoCodec::Qsv`] consume NV12 D3D11 textures
//! directly. [`VideoCodec::Fallback`] accepts I420 system-memory frames or
//! downloads a texture through the conversion service. The hardware and software classes
//! intentionally do not fall back into one another; use
//! [`RuntimeCodecProbe`], or the SDK's `VideoCodecCatalog`, to choose an
//! available implementation.
//!
//! ```no_run
//! use std::{sync::Arc, task::Poll};
//!
//! use nictus_core::{
//!     codec::{
//!         VideoCodec,
//!         VideoCodecId,
//!         VideoCodecType,
//!         VideoFrame,
//!         VideoFramePayload,
//!         VideoFrameType,
//!     },
//!     graphics::{Graphics, Texture},
//!     codec::encoder::{VideoEncoder, VideoEncoderOptions},
//! };
//!
//! fn encode_one(
//!     texture: Texture,
//!     graphics: Arc<Graphics>,
//! ) -> Result<(), Box<dyn std::error::Error>> {
//!     let mut encoder = VideoEncoder::new(
//!         VideoEncoderOptions {
//!             codec: VideoCodec::Nvidia(VideoCodecType::Encoder(VideoCodecId::AVC)),
//!             width: 1920,
//!             height: 1080,
//!             fps: 60,
//!             bitrate: 12_000_000,
//!             max_bitrate: 15_000_000,
//!             min_bitrate: 6_000_000,
//!         },
//!         graphics,
//!     )?;
//!
//!     let _accepted = encoder.encode(VideoFrame {
//!         ty: VideoFrameType::Key,
//!         width: 1920,
//!         height: 1080,
//!         timestamp_us: 0,
//!         rtp_timestamp: 0,
//!         payload: VideoFramePayload::D3D11Texture { texture },
//!     })?;
//!
//!     loop {
//!         match encoder.next_packet()? {
//!             Poll::Ready(packet) => {
//!                 let _encoded_bytes = packet.bytes();
//!             }
//!             Poll::Pending => break,
//!         }
//!     }
//!
//!     Ok(())
//! }
//! ```

pub mod catalog;
pub mod decoder;
pub mod encoder;

use std::{
    collections::HashMap,
    marker::PhantomData,
    str::FromStr,
    sync::{Arc, OnceLock, Weak},
};

use ffmpeg_sys_next::{AV_PKT_FLAG_KEY, AVPacket, av_log_set_callback, av_packet_unref};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::{
    codec::encoder::{VideoEncoder, VideoEncoderOptions},
    graphics::Texture,
};

pub use catalog::{VideoCodecCatalog, VideoCodecInfo};

#[derive(Clone, Copy, Debug)]
struct FrameTimestamp {
    rtp_timestamp: u32,
    capture_timestamp_us: i64,
}

/// Associates codec timestamps with the original RTP and capture timestamps.
pub(crate) struct FrameTimestampTracker {
    pending: HashMap<i64, FrameTimestamp>,
    last: Option<FrameTimestamp>,
}

impl FrameTimestampTracker {
    pub(crate) fn new() -> Self {
        Self {
            pending: HashMap::new(),
            last: None,
        }
    }

    pub(crate) fn insert(
        &mut self,
        codec_timestamp: i64,
        rtp_timestamp: u32,
        capture_timestamp_us: i64,
    ) {
        let timestamp = FrameTimestamp {
            rtp_timestamp,
            capture_timestamp_us,
        };
        self.pending.insert(codec_timestamp, timestamp);
        self.last = Some(timestamp);
    }

    pub(crate) fn resolve(&mut self, codec_timestamp: i64) -> (u32, i64) {
        let timestamp = self
            .pending
            .remove(&codec_timestamp)
            .or(self.last)
            .unwrap_or(FrameTimestamp {
                rtp_timestamp: 0,
                capture_timestamp_us: 0,
            });

        (timestamp.rtp_timestamp, timestamp.capture_timestamp_us)
    }

    pub(crate) fn clear(&mut self) {
        self.pending.clear();
        self.last = None;
    }
}

/// A video codec identity exposed by this module.
///
/// `AVC` is the broad-compatibility choice. `HEVC` provides better compression
/// with wider hardware support than AV1. `AV1` can provide the best compression
/// efficiency but requires an available AV1 encoder and browser decoder.
/// Codec selection is intentionally separate from backend selection;
/// [`VideoCodec`] combines the two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VideoCodecId {
    /// AOMedia AV1.
    #[serde(rename = "av1")]
    AV1,
    /// ITU-T H.264/AVC.
    #[serde(rename = "avc")]
    AVC,
    /// ITU-T H.265/HEVC.
    #[serde(rename = "hevc")]
    HEVC,
}

impl FromStr for VideoCodecId {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Ok(match value.trim().to_ascii_lowercase().as_str() {
            "av1" => Self::AV1,
            "avc" => Self::AVC,
            "hevc" => Self::HEVC,
            _ => return Err(format!("unsupport the video codec ${value}")),
        })
    }
}

/// Whether a frame must be encoded independently or may reference earlier
/// frames.
///
/// A key frame is self-contained and is required when a new receiver joins or
/// after a stream reset. A delta frame can reference earlier frames and is
/// normally smaller. Hardware encoders may ignore a key-frame request when
/// their codec context cannot satisfy it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoFrameType {
    /// Force an IDR/key frame.
    Key,
    /// Allow the encoder to emit a predicted frame.
    Delta,
}

/// Storage for one video frame.
///
/// Hardware textures use BGRA, RGBA, or NV12. Software frames use contiguous
/// YUV420P/I420. The payload owns shared storage; submitting a frame does not
/// transfer the caller's allocation or require the caller to keep a raw
/// pointer alive.
///
/// For a hardware frame, the texture must belong to the same
/// [`crate::graphics::Graphics`] device supplied to [`VideoEncoder::new`]. The
/// encoder validates that relationship before handing the texture to FFmpeg.
#[derive(Clone)]
pub enum VideoFramePayload {
    /// A D3D11 texture that the encoder can consume directly or convert.
    D3D11Texture {
        /// Retained reference to the source texture.
        ///
        /// The encoder retains this reference through FFmpeg until the encoded
        /// frame has been released. Callers can drop their own reference
        /// immediately after [`VideoEncoder::encode`] returns; a frame rejected
        /// with `Poll::Pending` has already been dropped by the encoder.
        texture: Texture,
    },
    /// A software YUV420P/I420 image in system memory.
    Software {
        /// Contiguous YUV420P storage.
        ///
        /// The plane order is Y, U, then V. Each plane starts immediately after
        /// the previous plane's final padded row.
        data: Arc<[u8]>,
        /// Byte stride of the Y, U, and V planes.
        ///
        /// The Y stride must be at least `width`; each chroma stride must be at
        /// least `width / 2`.
        strides: [u32; 3],
    },
}

/// One input or decoded video frame.
///
/// Payload storage remains owned by the frame. Hardware submissions retain an
/// additional texture reference until every encoder consumer releases it.
///
/// ```
/// use std::sync::Arc;
///
/// use nictus_core::{
///     codec::{VideoFrame, VideoFrameType},
///     graphics::Texture,
/// };
///
/// fn frame(texture: Texture) -> VideoFrame {
///     VideoFrame::d3d11(VideoFrameType::Delta, texture, 1920, 1080, 16_667, 1_500)
/// }
/// ```
pub struct VideoFrame {
    /// Requested frame type.
    pub ty: VideoFrameType,
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Presentation timestamp in microseconds.
    pub timestamp_us: u64,
    /// RTP timestamp using the 90 kHz video clock.
    pub rtp_timestamp: u32,
    /// Frame payload.
    pub payload: VideoFramePayload,
}

/// Storage for one decoded video frame.
#[derive(Clone)]
pub enum DecodedVideoFramePayload {
    /// A D3D11 texture retained by the decoder pool.
    D3D11(Texture),
    /// Tightly packed I420 planes in system memory.
    Software {
        /// Contiguous Y, U, then V plane data.
        data: Arc<[u8]>,
        /// Byte strides for the Y, U, and V planes.
        strides: [u32; 3],
    },
}

/// One decoded video frame delivered by [`decoder::VideoDecoder`].
#[derive(Clone)]
pub struct DecodedVideoFrame {
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Presentation timestamp in microseconds.
    pub timestamp_us: u64,
    /// RTP timestamp using the 90 kHz video clock.
    pub rtp_timestamp: u32,
    /// Decoded frame storage.
    pub payload: DecodedVideoFramePayload,
}

impl VideoFrame {
    /// Creates a D3D11-backed frame.
    ///
    /// Hardware encoders require NV12 at the configured output size. The
    /// software fallback can also download other supported texture formats.
    ///
    /// `timestamp_us` is an absolute Unix timestamp; it is used to derive the
    /// 90 kHz FFmpeg PTS. `rtp_timestamp` is carried separately for RTP
    /// consumers and is not recalculated here.
    ///
    /// ```no_run
    /// # use nictus_core::graphics::Texture;
    /// # use nictus_core::codec::{VideoFrame, VideoFrameType};
    /// # fn frame(texture: Texture) -> VideoFrame {
    /// VideoFrame::d3d11(
    ///     VideoFrameType::Delta,
    ///     texture,
    ///     1920,
    ///     1080,
    ///     1_700_000_000_000_000,
    ///     90_000,
    /// )
    /// # }
    /// ```
    pub fn d3d11(
        ty: VideoFrameType,
        texture: Texture,
        width: u32,
        height: u32,
        timestamp_us: u64,
        rtp_timestamp: u32,
    ) -> Self {
        Self {
            ty,
            width,
            height,
            timestamp_us,
            rtp_timestamp,
            payload: VideoFramePayload::D3D11Texture { texture },
        }
    }

    /// Creates a contiguous YUV420P/I420 frame.
    ///
    /// The encoder validates plane strides and payload length when the frame
    /// is submitted. `data` must contain all three planes with no hidden
    /// references to a temporary buffer.
    ///
    /// ```no_run
    /// # use std::sync::Arc;
    /// # use nictus_core::codec::{VideoFrame, VideoFrameType};
    /// let data = Arc::<[u8]>::from(vec![0; 1920 * 1080 * 3 / 2]);
    /// let frame = VideoFrame::i420(
    ///     VideoFrameType::Key,
    ///     data,
    ///     [1920, 960, 960],
    ///     1920,
    ///     1080,
    ///     1_700_000_000_000_000,
    ///     90_000,
    /// );
    /// # let _ = frame;
    /// ```
    pub fn i420(
        ty: VideoFrameType,
        data: Arc<[u8]>,
        strides: [u32; 3],
        width: u32,
        height: u32,
        timestamp_us: u64,
        rtp_timestamp: u32,
    ) -> Self {
        Self {
            ty,
            width,
            height,
            timestamp_us,
            rtp_timestamp,
            payload: VideoFramePayload::Software { data, strides },
        }
    }
}

/// One PCM frame of signed 16-bit samples, interleaved by channel.
#[derive(Clone, Debug)]
pub struct AudioFrame {
    /// Number of samples in each channel.
    pub frames: usize,
    /// Number of interleaved channels.
    pub channels: usize,
    /// Sample rate in hertz.
    pub sample_rate: i32,
    /// Capture time in milliseconds.
    pub timestamp_ms: i64,
    /// Interleaved samples.
    pub samples: Vec<i16>,
}

/// Whether a codec identifier is used for encoding or decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VideoCodecType {
    /// Encoding direction.
    Encoder(VideoCodecId),
}

/// One FFmpeg codec implementation and its hardware family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VideoCodec {
    /// NVIDIA NVENC implementation using D3D11 interop.
    Nvidia(VideoCodecType),
    /// Intel Quick Sync Video implementation.
    Qsv(VideoCodecType),
    /// Software FFmpeg fallback.
    Fallback(VideoCodecType),
}

impl VideoCodec {
    /// Returns the codec direction and identifier.
    ///
    /// ```
    /// use nictus_core::codec::{VideoCodec, VideoCodecId, VideoCodecType};
    ///
    /// let codec = VideoCodec::Fallback(VideoCodecType::Encoder(VideoCodecId::AVC));
    ///
    /// assert_eq!(codec.ty(), VideoCodecType::Encoder(VideoCodecId::AVC),);
    /// ```
    pub fn ty(&self) -> VideoCodecType {
        match *self {
            Self::Nvidia(ty) => ty,
            Self::Qsv(ty) => ty,
            Self::Fallback(ty) => ty,
        }
    }

    /// Returns the FFmpeg name for this implementation.
    ///
    /// ```
    /// use nictus_core::codec::{VideoCodec, VideoCodecId, VideoCodecType};
    ///
    /// let codec = VideoCodec::Nvidia(VideoCodecType::Encoder(VideoCodecId::AVC));
    ///
    /// assert_eq!(codec.codec_name(), "h264_nvenc");
    /// ```
    pub fn codec_name(&self) -> &'static str {
        match self {
            Self::Nvidia(ty) => match ty {
                VideoCodecType::Encoder(id) => match id {
                    VideoCodecId::AV1 => "av1_nvenc",
                    VideoCodecId::AVC => "h264_nvenc",
                    VideoCodecId::HEVC => "hevc_nvenc",
                },
            },
            Self::Qsv(ty) => match ty {
                VideoCodecType::Encoder(id) => match id {
                    VideoCodecId::AV1 => "av1_qsv",
                    VideoCodecId::AVC => "h264_qsv",
                    VideoCodecId::HEVC => "hevc_qsv",
                },
            },
            Self::Fallback(ty) => match ty {
                VideoCodecType::Encoder(id) => match id {
                    VideoCodecId::AV1 => "librav1e",
                    VideoCodecId::AVC => "libx264",
                    VideoCodecId::HEVC => "libx265",
                },
            },
        }
    }
}

/// Probes FFmpeg encoder implementations available on the current machine.
///
/// Implementations are returned in preference order: NVIDIA, Intel QSV, then
/// software fallback. Each candidate is actually opened with the supplied
/// `Graphics` device and a standard probe configuration, so registered encoders
/// without usable hardware are excluded.
///
/// ```no_run
/// use std::sync::Arc;
///
/// use nictus_core::{
///     codec::{RuntimeCodecProbe, VideoCodecId, VideoCodecType},
///     graphics::Graphics,
/// };
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let graphics = Arc::new(Graphics::new()?);
/// let probe = RuntimeCodecProbe::new(graphics);
/// let codecs = probe.probe(VideoCodecType::Encoder(VideoCodecId::AVC));
///
/// assert!(!codecs.is_empty());
/// # Ok(())
/// # }
/// ```
pub struct RuntimeCodecProbe {
    graphics: Arc<crate::graphics::Graphics>,
}

struct ProbeCacheEntry {
    graphics: Weak<crate::graphics::Graphics>,
    codecs: Vec<VideoCodec>,
}

type ProbeCache = Mutex<HashMap<(VideoCodecType, usize), ProbeCacheEntry>>;

static PROBE_CACHE: OnceLock<ProbeCache> = OnceLock::new();

impl RuntimeCodecProbe {
    /// Creates a probe bound to one shared graphics device.
    pub fn new(graphics: Arc<crate::graphics::Graphics>) -> Self {
        Self { graphics }
    }

    /// Returns the usable encoder implementations for one codec direction.
    ///
    /// Probes open full encoder contexts with a small 1280x720 configuration,
    /// so the first call can be relatively expensive. Results are cached per
    /// codec direction and shared graphics-device identity; later calls return
    /// the cached list without reopening hardware contexts. The cache keeps
    /// only a weak device reference and verifies it before reuse, so an old
    /// result cannot be returned after an `Arc` address is recycled.
    pub fn probe(&self, ty: VideoCodecType) -> Vec<VideoCodec> {
        let cache = PROBE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        let key = (ty, Arc::as_ptr(&self.graphics) as usize);
        if let Some(entry) = cache.lock().get(&key)
            && entry
                .graphics
                .upgrade()
                .is_some_and(|graphics| Arc::ptr_eq(&graphics, &self.graphics))
        {
            return entry.codecs.clone();
        }

        let codecs = self.probe_uncached(ty);
        cache.lock().insert(
            key,
            ProbeCacheEntry {
                graphics: Arc::downgrade(&self.graphics),
                codecs: codecs.clone(),
            },
        );

        codecs
    }

    fn probe_uncached(&self, ty: VideoCodecType) -> Vec<VideoCodec> {
        let mut codecs = Vec::with_capacity(3);
        for codec in [
            VideoCodec::Nvidia(ty),
            VideoCodec::Qsv(ty),
            VideoCodec::Fallback(ty),
        ] {
            let options = VideoEncoderOptions {
                codec,
                width: 1280,
                height: 720,
                fps: 30,
                bitrate: 2_000_000,
                max_bitrate: 3_000_000,
                min_bitrate: 1_000_000,
            };

            if VideoEncoder::new(options, self.graphics.clone()).is_ok() {
                codecs.push(codec);
            }
        }

        codecs
    }
}

/// A borrowed encoded packet.
///
/// The packet remains valid only while this value and the originating
/// [`VideoEncoder`] coexist. Dropping it releases the FFmpeg packet payload and
/// makes the reusable packet available to the next
/// [`VideoEncoder::next_packet`] call. Copy any bytes that must outlive this
/// value.
pub struct PacketRef<'a> {
    ptr: *mut AVPacket,
    _encoder: PhantomData<&'a mut VideoEncoder>,
}

impl<'a> PacketRef<'a> {
    pub(crate) fn from_raw(ptr: *mut AVPacket) -> Self {
        assert!(!ptr.is_null());

        Self {
            ptr,
            _encoder: PhantomData,
        }
    }

    /// Returns the encoded bytes.
    ///
    /// The returned slice borrows the encoder's reusable FFmpeg packet. It
    /// must not be retained after this `PacketRef` is dropped.
    ///
    /// ```
    /// # use nictus_core::codec::{PacketRef, encoder::VideoEncoder};
    /// # use std::task::Poll;
    /// # fn example(encoder: &mut VideoEncoder) -> Result<(), Box<dyn std::error::Error>> {
    /// if let Poll::Ready(packet) = encoder.next_packet()? {
    ///     let bytes = packet.bytes();
    ///     assert!(bytes.len() <= 8 * 1024 * 1024);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn bytes(&self) -> &[u8] {
        let packet = unsafe { &*self.ptr };
        if packet.size <= 0 || packet.data.is_null() {
            return &[];
        }

        unsafe { std::slice::from_raw_parts(packet.data, packet.size as usize) }
    }

    /// Returns whether the packet is a key frame.
    ///
    /// ```
    /// # use nictus_core::codec::encoder::VideoEncoder;
    /// # use std::task::Poll;
    /// # fn example(encoder: &mut VideoEncoder) -> Result<(), Box<dyn std::error::Error>> {
    /// if let Poll::Ready(packet) = encoder.next_packet()? {
    ///     let _is_keyframe = packet.is_keyframe();
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn is_keyframe(&self) -> bool {
        let packet = unsafe { &*self.ptr };
        packet.flags & AV_PKT_FLAG_KEY != 0
    }

    /// Returns the packet timestamp in the encoder time base.
    ///
    /// ```
    /// # use nictus_core::codec::encoder::VideoEncoder;
    /// # use std::task::Poll;
    /// # fn example(encoder: &mut VideoEncoder) -> Result<(), Box<dyn std::error::Error>> {
    /// if let Poll::Ready(packet) = encoder.next_packet()? {
    ///     let _pts = packet.pts();
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn pts(&self) -> i64 {
        unsafe { (*self.ptr).pts }
    }
}

impl Drop for PacketRef<'_> {
    fn drop(&mut self) {
        unsafe {
            av_packet_unref(self.ptr);
        }
    }
}

mod logger {
    use std::ffi::{CStr, c_char, c_int, c_void};

    use ffmpeg_sys_next::va_list;

    unsafe extern "C" {
        // Write formatted data from variable argument list to sized buffer
        // Composes a string with the same text that would be printed if format
        // was used on printf, but using the elements in the variable argument
        // list identified by arg instead of additional function arguments and
        // storing the resulting content as a C string in the buffer pointed by
        // s (taking n as the maximum buffer capacity to fill).
        //
        // If the resulting string would be longer than n-1 characters, the
        // remaining characters are discarded and not stored, but counted for
        // the value returned by the function.
        //
        // Internally, the function retrieves arguments from the list identified
        // by arg as if va_arg was used on it, and thus the state of arg is
        // likely to be altered by the call.
        //
        // In any case, arg should have been initialized by va_start at some
        // point before the call, and it is expected to be released by va_end at
        // some point after the call.
        #[allow(improper_ctypes)]
        fn vsnprintf(s: *mut c_char, n: usize, format: *const c_char, args: va_list) -> c_int;
    }

    #[allow(improper_ctypes_definitions)]
    pub unsafe extern "C" fn logger_proc(
        _: *mut c_void,
        level: c_int,
        message: *const c_char,
        args: va_list,
    ) {
        if message.is_null() {
            return;
        }

        let mut chars: [c_char; 1024] = [0; 1024];
        unsafe { vsnprintf(chars.as_mut_ptr(), chars.len(), message, args) };

        if let Ok(message) = unsafe { CStr::from_ptr(chars.as_ptr()) }.to_str() {
            let message = message.trim();

            match level {
                0 | 8 | 16 => {
                    tracing::error!(target: "codec", "{message}");
                }
                24 => {
                    tracing::warn!(target: "codec", "{message}");
                }
                32 => {
                    tracing::info!(target: "codec", "{message}");
                }
                _ => {
                    tracing::debug!(target: "codec", "{message}");
                }
            }
        }
    }
}

/// Routes FFmpeg log messages through the `tracing` `codec` target.
///
/// FFmpeg stores this callback process-wide, so installation affects every
/// encoder and probe context in the current process. Call this once
/// during runtime initialization, before codec work that may emit diagnostics.
/// Installing the callback again simply replaces the active FFmpeg logger.
///
/// The callback may run concurrently from FFmpeg worker threads. Logging must
/// therefore remain thread-safe, and callers must not assume that the callback
/// is tied to the lifetime of an individual codec instance.
///
/// ```no_run
/// nictus_core::codec::set_log_handler();
/// // Run codec work.
/// nictus_core::codec::remove_log_handler();
/// ```
pub fn set_log_handler() {
    unsafe {
        av_log_set_callback(Some(logger::logger_proc));
    }
}

/// Restores FFmpeg's default process-wide logging callback.
///
/// Call this after all codec contexts have been dropped and before a host
/// runtime uninstalls its tracing subscriber. Because FFmpeg logging is global,
/// removing the callback also affects any other FFmpeg users in the process.
pub fn remove_log_handler() {
    unsafe {
        av_log_set_callback(None);
    }
}
