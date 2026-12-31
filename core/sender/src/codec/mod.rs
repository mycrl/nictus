//! Low-latency video encoding for D3D11 textures and system-memory frames.
//!
//! Hardware encoding accepts NV12 [`crate::media::Texture`] surfaces.
//! Software encoding accepts three shared YUV420P/I420 plane buffers with
//! explicit row strides or downloads a D3D11 texture into I420 through
//! [`crate::media`]. This module never performs direct D3D11 COM operations.
//!
//! Runtime probing opens a short-lived encoder context for each candidate.
//! Hardware compatibility is therefore validated on the shared `Graphics`
//! device instead of relying only on FFmpeg's registered codec list. The module
//! targets Windows.
//!
//! [`VideoCodec::Nvidia`] and [`VideoCodec::Qsv`] consume NV12 D3D11 textures
//! directly. [`VideoCodec::Fallback`] accepts I420 system-memory frames or
//! downloads a texture through the D3D11 conversion path. The hardware and software classes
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
//!         encoder::{VideoEncoder, VideoEncoderOptions},
//!     },
//!     graphics::Graphics,
//!     media::{Texture, VideoFrame, VideoFramePayload, VideoFrameType},
//! };
//!
//! fn encode_one(
//!     texture: Arc<Texture>,
//!     graphics: Arc<Graphics>,
//! ) -> Result<(), Box<dyn std::error::Error>> {
//!     let mut encoder = VideoEncoder::new(
//!         VideoEncoderOptions {
//!             codec: VideoCodec::Nvidia(VideoCodecId::AVC),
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
//!         payload: VideoFramePayload::D3D11Texture {
//!             texture,
//!             array_index: 0,
//!         },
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

pub mod decoder;
pub mod encoder;

use std::{
    collections::HashMap,
    ffi::CString,
    marker::PhantomData,
    str::FromStr,
    sync::{Arc, OnceLock, Weak},
};

use ffmpeg_dev_sys::{
    AV_PKT_FLAG_KEY, AVDictionary, AVPacket, av_dict_free, av_dict_set, av_log_set_callback,
    av_packet_unref,
};

use parking_lot::Mutex;

use crate::codec::encoder::{VideoEncoder, VideoEncoderError, VideoEncoderOptions};

/// Canonical FFmpeg name for a supported encoder implementation.
///
/// The names map directly to the encoders registered by FFmpeg and are also
/// used as stable serialized configuration values. Parsing is
/// case-insensitive and ignores surrounding whitespace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub enum VideoEncoderName {
    /// NVIDIA AV1 (`av1_nvenc`).
    #[cfg_attr(feature = "serde", serde(rename = "av1_nvenc"))]
    Av1Nvenc,
    /// Intel QSV AV1 (`av1_qsv`).
    #[cfg_attr(feature = "serde", serde(rename = "av1_qsv"))]
    Av1Qsv,
    /// NVIDIA HEVC (`hevc_nvenc`).
    #[cfg_attr(feature = "serde", serde(rename = "hevc_nvenc"))]
    HevcNvenc,
    /// Intel QSV HEVC (`hevc_qsv`).
    #[cfg_attr(feature = "serde", serde(rename = "hevc_qsv"))]
    HevcQsv,
    /// NVIDIA H.264/AVC (`h264_nvenc`).
    #[cfg_attr(feature = "serde", serde(rename = "h264_nvenc"))]
    AvcNvenc,
    /// Intel QSV H.264/AVC (`h264_qsv`).
    #[cfg_attr(feature = "serde", serde(rename = "h264_qsv"))]
    AvcQsv,
    /// FFmpeg's software H.264/AVC encoder (`libx264`).
    #[cfg_attr(feature = "serde", serde(rename = "libx264"))]
    AvcX264,
}

impl VideoEncoderName {
    /// Returns the exact FFmpeg encoder name.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Av1Nvenc => "av1_nvenc",
            Self::Av1Qsv => "av1_qsv",
            Self::HevcNvenc => "hevc_nvenc",
            Self::HevcQsv => "hevc_qsv",
            Self::AvcNvenc => "h264_nvenc",
            Self::AvcQsv => "h264_qsv",
            Self::AvcX264 => "libx264",
        }
    }
}

impl std::fmt::Display for VideoEncoderName {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for VideoEncoderName {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Ok(match value.trim().to_ascii_lowercase().as_str() {
            "av1_nvenc" => Self::Av1Nvenc,
            "av1_qsv" => Self::Av1Qsv,
            "hevc_nvenc" => Self::HevcNvenc,
            "hevc_qsv" => Self::HevcQsv,
            "h264_nvenc" => Self::AvcNvenc,
            "h264_qsv" => Self::AvcQsv,
            "libx264" => Self::AvcX264,
            _ => return Err(format!("unsupported video encoder name '{value}'")),
        })
    }
}

/// Canonical FFmpeg name for a supported hardware decoder implementation.
///
/// The names map directly to FFmpeg decoders that support D3D11VA output.
/// Parsing is case-insensitive and ignores surrounding whitespace.
///
/// ```
/// use nictus_core::codec::{VideoCodecId, VideoDecoderName};
///
/// assert_eq!(VideoDecoderName::Av1.to_string(), "av1");
/// assert_eq!(VideoDecoderName::Avc.to_string(), "h264");
/// assert_eq!(VideoCodecId::HEVC.decoder_name(), VideoDecoderName::Hevc);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub enum VideoDecoderName {
    /// Native AV1 decoder (`av1`).
    #[cfg_attr(feature = "serde", serde(rename = "av1"))]
    Av1,
    /// Native HEVC decoder (`hevc`).
    #[cfg_attr(feature = "serde", serde(rename = "hevc"))]
    Hevc,
    /// Native H.264/AVC decoder (`h264`).
    #[cfg_attr(feature = "serde", serde(rename = "h264"))]
    Avc,
}

impl VideoDecoderName {
    /// Returns the exact FFmpeg decoder name.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Av1 => "av1",
            Self::Hevc => "hevc",
            Self::Avc => "h264",
        }
    }

    /// Returns the codec decoded by this implementation.
    pub const fn codec_id(&self) -> VideoCodecId {
        match self {
            Self::Av1 => VideoCodecId::AV1,
            Self::Hevc => VideoCodecId::HEVC,
            Self::Avc => VideoCodecId::AVC,
        }
    }
}

impl std::fmt::Display for VideoDecoderName {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for VideoDecoderName {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Ok(match value.trim().to_ascii_lowercase().as_str() {
            "av1" => Self::Av1,
            "hevc" => Self::Hevc,
            "h264" => Self::Avc,
            _ => return Err(format!("unsupported video decoder name '{value}'")),
        })
    }
}

/// A video codec identity exposed by this module.
///
/// `AVC` is the broad-compatibility choice. `HEVC` provides better compression
/// with wider hardware support than AV1. `AV1` can provide the best compression
/// efficiency but requires an available AV1 encoder and browser decoder.
/// Codec selection is intentionally separate from backend selection;
/// [`VideoCodec`] combines the two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub enum VideoCodecId {
    /// AOMedia AV1.
    #[cfg_attr(feature = "serde", serde(rename = "av1"))]
    AV1,
    /// ITU-T H.264/AVC.
    #[cfg_attr(feature = "serde", serde(rename = "avc"))]
    AVC,
    /// ITU-T H.265/HEVC.
    #[cfg_attr(feature = "serde", serde(rename = "hevc"))]
    HEVC,
}

impl VideoCodecId {
    /// Returns the canonical encoder names that can produce this codec.
    ///
    /// Hardware implementations are listed before the AVC software fallback.
    /// Availability still depends on the machine and the shared
    /// [`crate::graphics::Graphics`] device.
    pub const fn supported_encoder_names(&self) -> &'static [VideoEncoderName] {
        match self {
            Self::AV1 => &[VideoEncoderName::Av1Nvenc, VideoEncoderName::Av1Qsv],
            Self::HEVC => &[VideoEncoderName::HevcNvenc, VideoEncoderName::HevcQsv],
            Self::AVC => &[
                VideoEncoderName::AvcNvenc,
                VideoEncoderName::AvcQsv,
                VideoEncoderName::AvcX264,
            ],
        }
    }

    /// Returns the native FFmpeg decoder that exposes D3D11VA for this codec.
    pub const fn decoder_name(&self) -> VideoDecoderName {
        match self {
            Self::AV1 => VideoDecoderName::Av1,
            Self::HEVC => VideoDecoderName::Hevc,
            Self::AVC => VideoDecoderName::Avc,
        }
    }
}

impl FromStr for VideoCodecId {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Ok(match value.trim().to_ascii_lowercase().as_str() {
            "av1" => Self::AV1,
            "avc" => Self::AVC,
            "hevc" => Self::HEVC,
            _ => return Err(format!("unsupported video codec '{value}'")),
        })
    }
}

/// One FFmpeg codec implementation and its hardware family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub enum VideoCodec {
    /// NVIDIA NVENC implementation using D3D11 interop.
    Nvidia(VideoCodecId),
    /// Intel Quick Sync Video implementation.
    Qsv(VideoCodecId),
    /// Software H.264 fallback using FFmpeg's libx264.
    Fallback,
}

impl VideoCodec {
    /// Returns the video codec produced by this encoder implementation.
    ///
    /// ```
    /// use nictus_core::codec::{VideoCodec, VideoCodecId};
    ///
    /// let codec = VideoCodec::Fallback;
    ///
    /// assert_eq!(codec.codec_id(), VideoCodecId::AVC);
    /// ```
    pub const fn codec_id(&self) -> VideoCodecId {
        match *self {
            Self::Nvidia(id) | Self::Qsv(id) => id,
            Self::Fallback => VideoCodecId::AVC,
        }
    }

    /// Returns the FFmpeg encoder name for this implementation.
    ///
    /// ```
    /// use nictus_core::codec::{VideoCodec, VideoCodecId};
    ///
    /// let codec = VideoCodec::Nvidia(VideoCodecId::AVC);
    ///
    /// assert_eq!(codec.encoder_name().to_string(), "h264_nvenc");
    /// ```
    pub const fn encoder_name(&self) -> VideoEncoderName {
        match self {
            Self::Nvidia(id) => match id {
                VideoCodecId::AV1 => VideoEncoderName::Av1Nvenc,
                VideoCodecId::HEVC => VideoEncoderName::HevcNvenc,
                VideoCodecId::AVC => VideoEncoderName::AvcNvenc,
            },
            Self::Qsv(id) => match id {
                VideoCodecId::AV1 => VideoEncoderName::Av1Qsv,
                VideoCodecId::HEVC => VideoEncoderName::HevcQsv,
                VideoCodecId::AVC => VideoEncoderName::AvcQsv,
            },
            Self::Fallback => VideoEncoderName::AvcX264,
        }
    }
}

/// Probes FFmpeg encoder implementations available on the current machine.
///
/// Implementations are returned in preference order: NVIDIA, Intel QSV, then
/// the x264 software fallback for AVC. Each candidate is actually opened with
/// the supplied `Graphics` device and a standard probe configuration, so
/// registered encoders without usable hardware are excluded.
///
/// ```no_run
/// use std::sync::Arc;
///
/// use nictus_core::{
///     codec::{RuntimeCodecProbe, VideoCodecId},
///     graphics::Graphics,
/// };
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let graphics = Arc::new(Graphics::new()?);
/// let probe = RuntimeCodecProbe::new(graphics);
/// let codecs = probe.probe(VideoCodecId::AVC);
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

type ProbeCache = Mutex<HashMap<(VideoCodecId, usize), ProbeCacheEntry>>;

static PROBE_CACHE: OnceLock<ProbeCache> = OnceLock::new();

impl RuntimeCodecProbe {
    /// Creates a probe bound to one shared graphics device.
    pub fn new(graphics: Arc<crate::graphics::Graphics>) -> Self {
        Self { graphics }
    }

    /// Returns the usable encoder implementations for one video codec.
    ///
    /// Probes open full encoder contexts with a small 1280x720 configuration,
    /// so the first call can be relatively expensive. Results are cached per
    /// codec and shared graphics-device identity; later calls return the cached
    /// list without reopening hardware contexts. The cache keeps only a weak
    /// device reference and verifies it before reuse, so an old result cannot
    /// be returned after an `Arc` address is recycled.
    pub fn probe(&self, codec_id: VideoCodecId) -> Vec<VideoCodec> {
        let cache = PROBE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        let key = (codec_id, Arc::as_ptr(&self.graphics) as usize);
        if let Some(entry) = cache.lock().get(&key)
            && entry
                .graphics
                .upgrade()
                .is_some_and(|graphics| Arc::ptr_eq(&graphics, &self.graphics))
        {
            return entry.codecs.clone();
        }

        let codecs = self.probe_uncached(codec_id);
        cache.lock().insert(
            key,
            ProbeCacheEntry {
                graphics: Arc::downgrade(&self.graphics),
                codecs: codecs.clone(),
            },
        );

        codecs
    }

    fn probe_uncached(&self, codec_id: VideoCodecId) -> Vec<VideoCodec> {
        let mut candidates = vec![VideoCodec::Nvidia(codec_id), VideoCodec::Qsv(codec_id)];
        if codec_id == VideoCodecId::AVC {
            candidates.push(VideoCodec::Fallback);
        }

        let mut codecs = Vec::with_capacity(candidates.len());
        for codec in candidates {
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

struct AVOptions(*mut AVDictionary);

impl AVOptions {
    fn new() -> Self {
        Self(std::ptr::null_mut())
    }

    fn as_mut_raw(&mut self) -> *mut *mut AVDictionary {
        &mut self.0
    }

    fn insert(&mut self, key: &str, value: &str) {
        let key = CString::new(key).unwrap();
        let value = CString::new(value).unwrap();

        unsafe {
            av_dict_set(&mut self.0, key.as_ptr(), value.as_ptr(), 0);
        }
    }
}

impl Drop for AVOptions {
    fn drop(&mut self) {
        unsafe {
            av_dict_free(&mut self.0);
        }
    }
}

/// An owned encoded video packet with its timing and key-frame metadata.
///
/// Unlike [`PacketRef`], this value can outlive the encoder and can be passed
/// between threads or into a [`decoder::VideoDecoder`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoPacket {
    bytes: Arc<[u8]>,
    pts: i64,
    keyframe: bool,
}

impl VideoPacket {
    /// Creates an owned packet from compressed bytes and metadata.
    pub fn new(bytes: impl Into<Arc<[u8]>>, pts: i64, keyframe: bool) -> Self {
        Self {
            bytes: bytes.into(),
            pts,
            keyframe,
        }
    }

    /// Returns the compressed packet bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Returns the presentation timestamp on the codec's 90 kHz clock.
    pub const fn pts(&self) -> i64 {
        self.pts
    }

    /// Returns whether the packet carries a key frame.
    pub const fn is_keyframe(&self) -> bool {
        self.keyframe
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

    /// Copies the borrowed packet into an owned [`VideoPacket`].
    pub fn to_video_packet(&self) -> VideoPacket {
        VideoPacket::new(self.bytes().to_vec(), self.pts(), self.is_keyframe())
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

    use ffmpeg_dev_sys::va_list;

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
/// is tied to the lifetime of an individual codec instance. Each formatted
/// message is limited to 1023 bytes before being forwarded to `tracing`;
/// longer FFmpeg diagnostics are truncated.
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
