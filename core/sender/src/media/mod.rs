//! Media frames and GPU-backed video resources shared by the sender pipeline.
//!
//! The types in this module separate transient producer data from media that
//! can safely cross an asynchronous boundary:
//!
//! - [`AudioFrameView`] is a borrowed, callback-scoped PCM view. Copy its
//!   samples into an owned [`AudioFrame`] before retaining them.
//! - [`VideoFrame`] owns shared GPU or CPU storage. Cloning a payload clones its
//!   [`Arc`] handles; it does not copy pixels.
//! - [`Texture`] shares either a [`texture_pool::TexturePool`] lease or a native
//!   hardware-decoder surface. Pooled slots remain reserved until the final
//!   `Arc<Texture>` is dropped.
//!
//! ## Address spaces and synchronization
//!
//! GPU-backed frames stay on the [`Graphics`] device that owns their
//! [`Texture`]. Hardware encoders require that this is the same `Arc<Graphics>`
//! supplied when the encoder was created. This module provides explicit
//! operations for the two ways out of GPU memory: [`Texture::convert_to_raw`]
//! converts into another D3D11 texture, while [`Texture::to_buffer`] copies an
//! NV12 image into a CPU-readable [`FrameBuffer`].
//!
//! Converting or downloading a texture is not free and may wait for GPU work.
//! Keep those operations off latency-sensitive capture callbacks unless the
//! pipeline has explicitly budgeted for them.
//!
//! ## Clocks and units
//!
//! Audio and video timestamps use different units and clocks:
//!
//! | Type | Timestamp |
//! | --- | --- |
//! | [`AudioFrame`] | milliseconds |
//! | [`AudioFrameView`] | microseconds |
//! | [`VideoFrame`] | absolute Unix time in microseconds and a 90 kHz RTP timestamp |
//!
//! These types carry timestamps unchanged. Producers are responsible for
//! monotonicity, consistent origins within a stream, and any conversion
//! required by the destination.

pub mod native;
pub mod texture_pool;

use std::sync::Arc;

use windows::Win32::Graphics::{
    Direct3D11::ID3D11Texture2D,
    Dxgi::Common::{
        DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_FORMAT_R8G8B8A8_UNORM,
    },
};

use crate::{
    graphics::Graphics,
    media::{native::NativeTexture, texture_pool::Slot},
};

/// An owned block of interleaved signed 16-bit PCM audio.
///
/// Use this type when samples must outlive the callback that produced them,
/// for example when publishing audio on a [`MediaPublisher`].
///
/// Samples are interleaved by channel. A stereo block with three sample frames
/// is stored as `[left_0, right_0, left_1, right_1, left_2, right_2]`, so
/// [`samples`](Self::samples) normally has
/// `frames * channels` elements.
///
/// This is a plain data transfer object and does not validate its fields.
/// Producers must provide a positive sample rate, at least one channel, and a
/// samples length that matches the declared geometry.
///
/// ```
/// use nictus_core::media::AudioFrame;
///
/// let frame = AudioFrame {
///     frames: 480,
///     channels: 2,
///     sample_rate: 48_000,
///     timestamp_ms: 10,
///     samples: vec![0; 480 * 2],
/// };
///
/// assert_eq!(frame.samples.len(), frame.frames * frame.channels);
/// ```
///
/// [`MediaPublisher`]: crate::session::MediaPublisher
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct AudioFrame {
    /// Number of PCM sample frames in each channel.
    ///
    /// This is not the number of elements in [`samples`](Self::samples). For
    /// stereo audio, one frame contributes two interleaved samples.
    pub frames: usize,
    /// Number of interleaved channels.
    ///
    /// The normal values are `1` for mono and `2` for stereo.
    pub channels: usize,
    /// Sample rate in hertz.
    ///
    /// For example, `48_000` represents 48 kHz audio.
    pub sample_rate: i32,
    /// Capture timestamp in milliseconds on the producer's clock.
    ///
    /// The sender forwards this value unchanged as WebRTC frame metadata. The
    /// producer is responsible for using one clock and increasing timestamps
    /// for successive blocks in a stream.
    pub timestamp_ms: i64,
    /// Interleaved signed 16-bit PCM samples.
    ///
    /// The expected length is `frames * channels`.
    pub samples: Vec<i16>,
}

/// A borrowed, callback-scoped view of interleaved signed 16-bit PCM audio.
///
/// Audio conversion emits this view without copying the sample data. Its
/// lifetime is tied to the backing storage supplied to the producer, and that
/// storage may be reused by the next callback. Copy
/// [`samples`](Self::samples) into a [`Vec`] or an owned [`AudioFrame`] before
/// the callback returns if the data must escape the callback.
///
/// Samples are interleaved by channel and normally contain
/// `frames * channels` elements. Like [`AudioFrame`], this is a plain data
/// view; the producer is responsible for providing consistent geometry.
///
/// ```
/// use nictus_core::media::{AudioFrame, AudioFrameView};
///
/// fn publishable(view: &AudioFrameView<'_>) -> AudioFrame {
///     AudioFrame {
///         frames: view.frames as usize,
///         channels: usize::from(view.channels),
///         sample_rate: view.sample_rate as i32,
///         timestamp_ms: view.timestamp_us.max(0) / 1_000,
///         samples: view.samples.to_vec(),
///     }
/// }
/// ```
#[derive(Debug)]
pub struct AudioFrameView<'a> {
    /// Sample rate in hertz.
    ///
    /// Converters and capture backends currently use sample rates that fit in
    /// [`i32`]; the narrower field matches their fixed output contract.
    pub sample_rate: u32,
    /// Number of interleaved channels.
    ///
    /// One frame contributes this many samples to
    /// [`samples`](Self::samples).
    pub channels: u16,
    /// Number of PCM frames in each channel.
    ///
    /// This is the number of samples per channel, not the total sample count.
    pub frames: u32,
    /// Timestamp in microseconds on the producer's clock.
    ///
    /// Capture timestamps are relative to the start of the capture stream.
    /// Converted audio uses a monotonic timeline whose chunk timestamps advance
    /// by the output chunk duration.
    pub timestamp_us: i64,
    /// Borrowed interleaved signed 16-bit PCM samples.
    ///
    /// The callback only guarantees this slice for the lifetime `'a`. Its
    /// length is normally `frames * channels`.
    pub samples: &'a [i16],
}

/// Requested coding dependency for one submitted video frame.
///
/// This is an input hint to the encoder, not a report of the packet type that
/// the encoder ultimately produces. Rate-control and GOP configuration can
/// still cause a delta request to become a key frame. Encoders can also defer
/// or ignore a key-frame request when their codec context cannot satisfy it.
///
/// Use the key-frame metadata on an encoded packet when the actual bitstream
/// dependency matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub enum VideoFrameType {
    /// Request an independently decodable IDR or key frame.
    ///
    /// A key frame is needed to start decoding, to let a new receiver join, or
    /// to recover after a stream reset. Whether the request is honored is
    /// reported by the encoded packet type.
    Key,
    /// Allow the encoder to emit a predicted frame.
    ///
    /// Predicted frames are normally smaller because they can reference
    /// earlier frames, but the encoder may still emit a key frame according to
    /// its GOP and rate-control settings.
    Delta,
}

/// The backing storage and pixel layout of one video frame.
///
/// A frame uses either GPU-resident D3D11 memory or system-memory I420 planes.
/// Both variants hold shared owners, so cloning a payload is cheap and keeps
/// the referenced storage alive without copying pixels.
///
/// # Hardware frames
///
/// [`D3D11Texture`](Self::D3D11Texture) references a [`Texture`] handle and one
/// zero-based array slice. Hardware NVENC and QSV backends consume NV12
/// textures directly. They require the texture and encoder to share the same
/// [`Graphics`] device and reject mismatched or unsupported inputs. The
/// software fallback can download a supported texture into I420 through the
/// device that owns that texture.
///
/// # Software frames
///
/// [`Software`](Self::Software) contains three independent YUV420P/I420
/// planes. The encoder copies the visible rows using the supplied byte
/// strides; padding at the end of each source row is ignored. Hardware
/// backends reject software frames.
///
/// # Lifetime
///
/// Submitting a frame does not transfer ownership away from the caller's
/// allocation. Every clone keeps the referenced [`Arc`] storage alive for as
/// long as that clone exists.
#[derive(Clone)]
pub enum VideoFramePayload {
    /// A D3D11 texture slice that the encoder can consume directly or convert.
    ///
    /// This variant is zero-copy for hardware NV12 encoding. Other supported
    /// formats use an explicit GPU download or conversion before software
    /// encoding.
    D3D11Texture {
        /// Shared ownership of the source texture.
        ///
        /// Cloning the payload increments the [`Arc`] count; it does not copy
        /// the texture. Hardware encoders retain this owner through FFmpeg
        /// until the encoded frame is released. The texture keeps both the
        /// shared [`Graphics`] device and, when it came from a pool, its slot
        /// reservation alive.
        texture: Arc<Texture>,
        /// Zero-based index of the texture-array slice containing the image.
        ///
        /// Nictus allocates single-slice textures, for which this value is
        /// `0`. For caller-provided texture arrays, the index must be less than
        /// the texture's array size.
        array_index: u32,
    },
    /// A YUV420P/I420 image stored in three system-memory planes.
    ///
    /// The Y plane contains `width * height` samples. Each chroma plane
    /// contains `(width / 2) * (height / 2)` samples. Frame dimensions must be
    /// non-zero and even. The encoder copies the visible bytes from each row;
    /// each plane can have additional row padding through its stride.
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use nictus_core::media::{VideoFrame, VideoFramePayload, VideoFrameType};
    ///
    /// let width = 640;
    /// let height = 360;
    /// let buffers = [
    ///     Arc::<[u8]>::from(vec![16; width * height]),
    ///     Arc::<[u8]>::from(vec![128; (width / 2) * (height / 2)]),
    ///     Arc::<[u8]>::from(vec![128; (width / 2) * (height / 2)]),
    /// ];
    ///
    /// let frame = VideoFrame {
    ///     ty: VideoFrameType::Delta,
    ///     width: width as u32,
    ///     height: height as u32,
    ///     timestamp_us: 1_700_000_000_016_667,
    ///     rtp_timestamp: 1_500,
    ///     payload: VideoFramePayload::Software {
    ///         buffers,
    ///         strides: [width as u32, (width / 2) as u32, (width / 2) as u32],
    ///     },
    /// };
    /// ```
    Software {
        /// Independent Y, U, and V plane buffers in that order.
        ///
        /// Each plane must contain at least `stride * rows` bytes. The Y plane
        /// has `height` rows; the U and V planes each have `height / 2` rows.
        /// Buffers are shared through [`Arc`], so creating or cloning the frame
        /// does not copy the planes.
        buffers: [Arc<[u8]>; 3],
        /// Byte stride of the Y, U, and V planes, in that order.
        ///
        /// The Y stride must be at least `width`; each chroma stride must be at
        /// least `width / 2`. Strides are byte counts, not pixel counts.
        strides: [u32; 3],
    },
}

/// One video frame submitted to the encoder and RTC pipeline.
///
/// A `VideoFrame` combines presentation metadata with owned [`VideoFramePayload`]
/// storage. The encoder configured for the session must use the same
/// [`width`](Self::width) and [`height`](Self::height). Hardware backends also
/// require an NV12 texture on their exact shared [`Graphics`] device, while the
/// software fallback accepts I420 buffers or a convertible texture.
///
/// The type is a plain data aggregate. Validation happens when the frame is
/// submitted to an encoder or converted for the RTC layer.
///
/// # Timing
///
/// [`timestamp_us`](Self::timestamp_us) is an absolute Unix timestamp in
/// microseconds. Encoders derive FFmpeg PTS from
/// `timestamp_us * 90 / 1000`. [`rtp_timestamp`](Self::rtp_timestamp) is a
/// separate 90 kHz RTP clock value and is forwarded unchanged. Derive both from
/// the same stream timeline when possible; for example:
///
/// ```ignore
/// let timestamp_us = unix_time_us;
/// let rtp_timestamp = ((u128::from(timestamp_us) * 90) / 1_000) as u32;
/// ```
///
/// ```
/// use std::sync::Arc;
///
/// use nictus_core::{
///     media::{Texture, VideoFrame, VideoFramePayload, VideoFrameType},
/// };
///
/// fn frame(texture: Arc<Texture>) -> VideoFrame {
///     let timestamp_us = 1_700_000_000_016_667;
///
///     VideoFrame {
///         ty: VideoFrameType::Delta,
///         width: 1920,
///         height: 1080,
///         timestamp_us,
///         rtp_timestamp: ((u128::from(timestamp_us) * 90) / 1_000) as u32,
///         payload: VideoFramePayload::D3D11Texture {
///             texture,
///             array_index: 0,
///         },
///     }
/// }
/// ```
pub struct VideoFrame {
    /// Requested coding dependency for this frame.
    ///
    /// The encoder treats this as a hint. Inspect the encoded packet to learn
    /// whether the bitstream frame is actually a key frame.
    pub ty: VideoFrameType,
    /// Visible frame width in pixels.
    ///
    /// This must match the encoder configuration. For a software payload it
    /// defines the plane geometry; for a hardware payload it must also be
    /// compatible with the texture used by the selected backend.
    pub width: u32,
    /// Visible frame height in pixels.
    ///
    /// This must match the encoder configuration. Hardware direct encoding
    /// requires the NV12 texture dimensions to match as well.
    pub height: u32,
    /// Absolute presentation timestamp as Unix time in microseconds.
    ///
    /// The value is forwarded as capture metadata and converted to a 90 kHz
    /// FFmpeg PTS by the encoder path.
    pub timestamp_us: u64,
    /// RTP presentation timestamp on the 90 kHz video clock.
    ///
    /// This value is carried separately from [`timestamp_us`](Self::timestamp_us)
    /// and is not recalculated by `VideoFrame`. It wraps naturally at 32 bits.
    /// Successive frames in one stream must use a consistent RTP timeline.
    pub rtp_timestamp: u32,
    /// Owned payload descriptor containing shared GPU or CPU storage.
    pub payload: VideoFramePayload,
}

/// One CPU-readable NV12 snapshot produced from a [`Texture`].
///
/// A `FrameBuffer` is detached from D3D11 memory: its [`data`](Self::data) is
/// an owned shared byte buffer that can outlive the source [`Texture`]. It is
/// useful for software encoders and other CPU consumers that need a stable
/// snapshot rather than zero-copy GPU storage.
///
/// # NV12 layout
///
/// Rows are tightly addressed by [`row_pitch`](Self::row_pitch), which can be
/// larger than [`width`](Self::width):
///
/// - Luma starts at byte `0` and occupies `height` rows. Each row contains
///   `width` valid bytes followed by `row_pitch - width` padding bytes.
/// - Interleaved UV starts at `row_pitch * height` and occupies `height / 2`
///   rows. Each row contains `width / 2` UV pairs, or `width` bytes of visible
///   data, followed by padding up to `row_pitch`.
///
/// Consequently, the minimum buffer length is
/// `row_pitch * (height + height / 2)`. A buffer returned by this crate can be
/// longer because its backing allocation follows the D3D11 depth pitch.
///
/// Cloning a `FrameBuffer` clones the shared [`Arc`] and does not copy pixels.
///
/// ```
/// use std::sync::Arc;
///
/// use nictus_core::media::FrameBuffer;
///
/// let buffer = FrameBuffer {
///     data: Arc::from(vec![0; 8 * 4 + 8 * 2]),
///     row_pitch: 8,
///     width: 8,
///     height: 4,
/// };
///
/// let uv_offset = buffer.row_pitch as usize * buffer.height as usize;
/// assert_eq!(uv_offset, 32);
/// ```
#[derive(Clone, Debug)]
pub struct FrameBuffer {
    /// Mapped NV12 bytes, including the padding described by
    /// [`row_pitch`](Self::row_pitch).
    ///
    /// The slice is immutable and shared. Reading it never requires access to
    /// the D3D11 device that produced it.
    pub data: Arc<[u8]>,
    /// Distance in bytes between consecutive luma or interleaved-chroma rows.
    ///
    /// The same pitch applies to the Y plane and the UV plane. It is always at
    /// least [`width`](Self::width), so consumers must use this value to step
    /// between rows instead of assuming tightly packed pixels.
    pub row_pitch: u32,
    /// Image width in pixels.
    ///
    /// Each luma row has this many visible bytes. Each interleaved-chroma row
    /// has `width / 2` visible UV pairs.
    pub width: u32,
    /// Image height in pixels.
    ///
    /// The luma plane has `height` rows and each chroma plane contributes
    /// `height / 2` interleaved rows.
    pub height: u32,
}

/// Pixel format accepted or produced by [`Texture`] and
/// [`texture_pool::TexturePool`].
///
/// These are the formats that participating D3D11 Video Processor and encoder
/// paths support. Each variant maps to one explicit `DXGI_FORMAT`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub enum TextureFormat {
    /// Four-channel 8-bit RGBA (`DXGI_FORMAT_R8G8B8A8_UNORM`).
    ///
    /// Channel order is red, green, blue, alpha in memory.
    RGBA,
    /// Four-channel 8-bit BGRA (`DXGI_FORMAT_B8G8R8A8_UNORM`).
    ///
    /// Channel order is blue, green, red, alpha in memory. This is the common
    /// Windows desktop and WGC layout.
    BGRA,
    /// Two-plane 8-bit NV12 (`DXGI_FORMAT_NV12`).
    ///
    /// The first plane contains full-resolution luma. The second contains
    /// half-height, interleaved U/V samples. NV12 width and height must be even
    /// when allocating a texture.
    NV12,
}

impl From<TextureFormat> for DXGI_FORMAT {
    /// Converts a media texture format to the matching DXGI format.
    ///
    /// ```
    /// use nictus_core::media::TextureFormat;
    /// use windows::Win32::Graphics::Dxgi::Common::{
    ///     DXGI_FORMAT, DXGI_FORMAT_NV12, DXGI_FORMAT_R8G8B8A8_UNORM,
    /// };
    ///
    /// assert_eq!(
    ///     DXGI_FORMAT::from(TextureFormat::RGBA),
    ///     DXGI_FORMAT_R8G8B8A8_UNORM,
    /// );
    /// assert_eq!(DXGI_FORMAT::from(TextureFormat::NV12), DXGI_FORMAT_NV12);
    /// ```
    fn from(format: TextureFormat) -> Self {
        match format {
            TextureFormat::BGRA => DXGI_FORMAT_B8G8R8A8_UNORM,
            TextureFormat::RGBA => DXGI_FORMAT_R8G8B8A8_UNORM,
            TextureFormat::NV12 => DXGI_FORMAT_NV12,
        }
    }
}

/// Shared ownership of one D3D11 texture.
///
/// A texture may be a lease from [`texture_pool::TexturePool`] or a native
/// surface returned by a hardware codec. Cloning `Arc<Texture>` shares the
/// underlying resource without copying pixels; pooled slots remain reserved
/// until the final owner is dropped.
///
/// A texture retains the shared [`Graphics`] instance, so its D3D11 device and
/// immediate context remain alive for the entire lease. WebRTC native frames
/// and hardware encoder inputs can therefore retain a texture without
/// depending on the lifetime of a WGC callback.
///
/// Keep extra owners short-lived. Holding frames for logging, queuing, or
/// diagnostics can exhaust the pool and cause newly captured frames to be
/// dropped.
///
/// `Texture` dereferences to [`NativeTexture`], so resource queries, conversion,
/// and CPU download methods are available without forwarding boilerplate.
pub struct Texture {
    inner: Arc<NativeTexture>,
    lease: Option<Arc<Slot>>,
}

impl Texture {
    /// Wraps a reserved pool slot.
    fn from_slot(slot: Arc<Slot>) -> Self {
        Self {
            inner: Arc::clone(&slot.texture),
            lease: Some(slot),
        }
    }

    /// Wraps a texture owned by a hardware decoder or another D3D11 producer.
    ///
    /// This takes ownership of the supplied COM texture and retains `graphics`
    /// so the device stays alive while any clone of this texture exists. The
    /// resulting texture has no pool reservation and therefore does not consume
    /// capacity from a [`texture_pool::TexturePool`].
    ///
    pub fn from_native(graphics: Arc<Graphics>, texture: ID3D11Texture2D) -> Self {
        Self {
            inner: NativeTexture::from_native(graphics, texture),
            lease: None,
        }
    }
}

// Pooled and decoder-owned textures expose the same D3D11 operations through
// their common resource. Only the optional pool lease is managed by Texture.
impl std::ops::Deref for Texture {
    type Target = NativeTexture;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl Drop for Texture {
    /// Releases a pool reservation, if this texture owns one.
    ///
    /// This runs only after the final `Arc<Texture>` owner is dropped. Other
    /// clones of the same lease continue to keep the reservation occupied.
    /// Decoder-owned textures have no lease, so dropping them only releases
    /// their underlying native resource.
    fn drop(&mut self) {
        if let Some(lease) = &self.lease {
            lease
                .occupied
                .store(false, std::sync::atomic::Ordering::Release);
        }
    }
}
