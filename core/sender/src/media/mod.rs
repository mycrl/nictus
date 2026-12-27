//! Media frames and GPU-backed video resources shared by the sender pipeline.
//!
//! The types in this module separate transient producer data from media that
//! can safely cross an asynchronous boundary:
//!
//! - [`AudioFrameView`] is a borrowed, callback-scoped PCM view. Copy its
//!   samples into an owned [`AudioFrame`] before retaining them.
//! - [`VideoFrame`] owns shared GPU or CPU storage. Cloning a payload clones its
//!   [`Arc`] handles; it does not copy pixels.
//! - [`Texture`] is an RAII lease on a texture allocated by
//!   [`texture_pool::TexturePool`]. The slot remains reserved until the last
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

pub mod texture_pool;

use std::{ffi::c_void, mem::ManuallyDrop, sync::Arc};

use windows::{
    Win32::Graphics::{
        Direct3D11::{
            D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ,
            D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
            D3D11_USAGE_STAGING, ID3D11Texture2D,
        },
        Dxgi::Common::{
            DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_FORMAT_R8G8B8A8_UNORM,
            DXGI_SAMPLE_DESC,
        },
    },
    core::Interface,
};

use crate::{
    graphics::{Graphics, GraphicsError},
    media::texture_pool::Slot,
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
/// [`D3D11Texture`](Self::D3D11Texture) references a [`Texture`] lease and one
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
        /// Shared ownership of the source texture lease.
        ///
        /// Cloning the payload increments the [`Arc`] count; it does not copy
        /// the texture. Hardware encoders retain this owner through FFmpeg
        /// until the encoded frame is released. The texture keeps both the
        /// shared [`Graphics`] device and its pool slot alive.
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

/// An RAII lease on one D3D11 texture owned by a
/// [`texture_pool::TexturePool`].
///
/// `Texture` values are created by a pool and normally held through
/// `Arc<Texture>`. Cloning that `Arc` creates another owner of the same lease;
/// it does not allocate or copy another texture. The pool slot remains
/// reserved until the last owner is dropped, even if capture has already
/// finished processing the frame.
///
/// A texture retains the shared [`Graphics`] instance, so its D3D11 device and
/// immediate context remain alive for the entire lease. WebRTC native frames
/// and hardware encoder inputs can therefore retain a texture without
/// depending on the lifetime of a WGC callback.
///
/// Keep extra owners short-lived. Holding frames for logging, queuing, or
/// diagnostics can exhaust the pool and cause newly captured frames to be
/// dropped.
pub struct Texture {
    slot: Arc<Slot>,
}

impl Texture {
    /// Wraps a slot whose occupancy bit was already reserved by the pool.
    fn from_slot(slot: Arc<Slot>) -> Self {
        Self { slot }
    }

    /// Returns the shared graphics device that owns this texture.
    ///
    /// The returned [`Arc`] keeps the device alive independently of this
    /// texture. Compare it with [`Arc::ptr_eq`] when checking whether a texture
    /// can be used directly with a hardware encoder or another GPU resource.
    pub fn graphics(&self) -> &Arc<Graphics> {
        &self.slot.graphics
    }

    /// Returns a borrowed reference to the underlying D3D11 texture.
    ///
    /// This is a zero-copy COM reference: it does not increment the reference
    /// count and is valid only while this [`Texture`] lease is alive. Use
    /// [`raw_handle`](Self::raw_handle) only at APIs that require an opaque
    /// pointer.
    pub fn as_raw(&self) -> &ID3D11Texture2D {
        &self.slot.texture
    }

    /// Returns the borrowed native `ID3D11Texture2D` pointer.
    ///
    /// The pointer is valid only while this lease is alive. It does not own a
    /// COM reference, so the receiver must not call `Release` on it and must
    /// not retain it after the texture is dropped or returned to its pool.
    ///
    /// Prefer [`as_raw`](Self::as_raw) in Rust. This method exists for C ABI
    /// and external SDK boundaries that exchange opaque pointers.
    pub fn raw_handle(&self) -> *mut c_void {
        self.slot.texture.as_raw().cast()
    }

    /// Converts and scales this texture directly into a caller-owned D3D11
    /// texture.
    ///
    /// The shared D3D11 Video Processor reads this lease's texture, writes the
    /// full target surface, and flushes the shared immediate context before
    /// returning. Target dimensions and pixel format come from the target
    /// texture descriptor, so one call performs both scaling and format
    /// conversion. The source must be a supported converter input, currently
    /// RGBA or BGRA; supported target formats are BGRA, RGBA, and NV12.
    ///
    /// The target must be a single-mip, single-sample,
    /// `D3D11_USAGE_DEFAULT` texture on the **same**
    /// [`Graphics`] device. It must be writable as a video-processor output,
    /// for example with render-target binding. A texture on another adapter or
    /// device returns [`GraphicsError::DeviceMismatch`]. Format, geometry, and
    /// processor failures are returned as [`GraphicsError::Converter`] or the
    /// underlying Windows error.
    ///
    /// This is a GPU-to-GPU conversion and does not download pixels to the
    /// CPU. Because it uses the pool's shared converter, concurrent calls are
    /// serialized. The flush submits work to D3D11 but does not provide a CPU
    /// synchronization point; consumers of the target must use normal D3D11
    /// ordering or mapping semantics.
    ///
    /// # Safety
    ///
    /// `target` must be null or a valid pointer to an `ID3D11Texture2D` that
    /// remains alive and exclusively available for writing for the duration of
    /// this call. The function borrows the COM object without adding a
    /// reference and never releases it. A null pointer is rejected as
    /// [`GraphicsError::TextureCreationFailed`].
    ///
    /// ```no_run
    /// use nictus_core::{graphics::GraphicsError, media::Texture};
    /// use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
    /// use windows::core::Interface;
    ///
    /// fn convert_to(
    ///     texture: &Texture,
    ///     target: &ID3D11Texture2D,
    /// ) -> Result<(), GraphicsError> {
    ///     // SAFETY: `target` is a live COM object owned by the caller and is
    ///     // not otherwise accessed while the conversion runs.
    ///     unsafe { texture.convert_to_raw(target.as_raw().cast()) }
    /// }
    /// ```
    pub unsafe fn convert_to_raw(&self, target: *mut c_void) -> Result<(), GraphicsError> {
        if target.is_null() {
            return Err(GraphicsError::TextureCreationFailed);
        }

        let target = ManuallyDrop::new(unsafe { ID3D11Texture2D::from_raw(target) });
        if unsafe { target.GetDevice()? }.as_raw() != self.slot.graphics.device().as_raw() {
            return Err(GraphicsError::DeviceMismatch);
        }

        self.slot
            .converter
            .lock()
            .convert(&self.slot.texture, &target)?;

        unsafe {
            self.slot.graphics.context().Flush();
        }

        Ok(())
    }

    /// Downloads or converts this texture into a CPU-readable NV12 snapshot.
    ///
    /// The operation has two paths:
    ///
    /// - BGRA and RGBA leases are scaled and converted to NV12 on the GPU, then
    ///   copied through a staging texture.
    /// - NV12 leases can only be downloaded at their existing dimensions.
    ///
    /// The staging bytes are copied once before the mapping is released, so the
    /// returned [`FrameBuffer`] does not retain a D3D11 mapping. Its data keeps
    /// the D3D11 row pitch and may include trailing depth-pitch padding. Use
    /// [`FrameBuffer::row_pitch`] to walk rows and do not interpret `data` as
    /// tightly packed `width * height * 3 / 2` bytes.
    ///
    /// `width` and `height` must be non-zero and even because the target is
    /// NV12. Matching an NV12 lease at different dimensions is rejected.
    /// Invalid geometry returns [`GraphicsError::InvalidSoftwareFrame`].
    /// D3D11 allocation, mapping, and converter failures are reported through
    /// the corresponding [`GraphicsError`] variants.
    ///
    /// A download copies the GPU resource and may wait for pending GPU work to
    /// finish. Avoid performing it on a capture callback when another pipeline
    /// stage can own the copy. This method is intended for single-slice
    /// textures such as those created by Nictus; it copies the resource rather
    /// than selecting an arbitrary array slice.
    ///
    /// # Panics
    ///
    /// Panics if the underlying DXGI format is not one of RGBA, BGRA, or NV12.
    ///
    /// ```no_run
    /// use nictus_core::{graphics::GraphicsError, media::{FrameBuffer, Texture}};
    ///
    /// fn snapshot(texture: &Texture) -> Result<FrameBuffer, GraphicsError> {
    ///     texture.to_buffer(texture.width(), texture.height())
    /// }
    /// ```
    pub fn to_buffer(&self, width: u32, height: u32) -> Result<FrameBuffer, GraphicsError> {
        if width == 0 || height == 0 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
            return Err(GraphicsError::InvalidSoftwareFrame);
        }

        let source = match self.texture_format() {
            TextureFormat::BGRA | TextureFormat::RGBA => {
                let target = {
                    let mut texture = None;
                    unsafe {
                        self.slot.graphics.device().CreateTexture2D(
                            &D3D11_TEXTURE2D_DESC {
                                Width: width,
                                Height: height,
                                MipLevels: 1,
                                ArraySize: 1,
                                Format: DXGI_FORMAT_NV12,
                                SampleDesc: DXGI_SAMPLE_DESC {
                                    Count: 1,
                                    Quality: 0,
                                },
                                Usage: D3D11_USAGE_DEFAULT,
                                BindFlags: (D3D11_BIND_RENDER_TARGET.0
                                    | D3D11_BIND_SHADER_RESOURCE.0)
                                    as u32,
                                CPUAccessFlags: 0,
                                MiscFlags: 0,
                            },
                            None,
                            Some(&mut texture),
                        )?;
                    }

                    texture.ok_or(GraphicsError::TextureCreationFailed)?
                };

                self.slot
                    .converter
                    .lock()
                    .convert(&self.slot.texture, &target)?;

                unsafe {
                    self.slot.graphics.context().Flush();
                }

                target
            }
            TextureFormat::NV12
                if self.slot.description.Width == width
                    && self.slot.description.Height == height =>
            {
                self.slot.texture.clone()
            }
            TextureFormat::NV12 => return Err(GraphicsError::InvalidSoftwareFrame),
        };

        let staging = {
            let mut texture = None;
            unsafe {
                self.slot.graphics.device().CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: width,
                        Height: height,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_NV12,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_STAGING,
                        BindFlags: 0,
                        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                        MiscFlags: 0,
                    },
                    None,
                    Some(&mut texture),
                )?;
            }

            texture.ok_or(GraphicsError::TextureCreationFailed)?
        };

        unsafe {
            self.slot.graphics.context().CopyResource(&staging, &source);
        }

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.slot
                .graphics
                .context()
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        }

        let row_pitch = mapped.RowPitch as usize;
        let width_usize = width as usize;
        let height_usize = height as usize;
        if row_pitch < width_usize || mapped.pData.is_null() {
            unsafe {
                self.slot.graphics.context().Unmap(&staging, 0);
            }

            return Err(GraphicsError::InvalidSoftwareFrame);
        }

        let required = row_pitch
            .checked_mul(height_usize)
            .and_then(|size| size.checked_add(row_pitch.checked_mul(height_usize / 2)?))
            .ok_or(GraphicsError::InvalidSoftwareFrame)?;

        let mapped_len = (mapped.DepthPitch as usize).max(required);
        let data = unsafe {
            let data = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), mapped_len).to_vec();

            self.slot.graphics.context().Unmap(&staging, 0);

            data
        };

        Ok(FrameBuffer {
            data: Arc::from(data.into_boxed_slice()),
            row_pitch: row_pitch as u32,
            width,
            height,
        })
    }

    /// Returns the number of array slices in the underlying D3D11 texture.
    ///
    /// A non-array texture reports `1`. This is the value of
    /// `D3D11_TEXTURE2D_DESC::ArraySize`, not a pixel dimension and not the
    /// index of the currently selected slice. When constructing a hardware
    /// [`VideoFramePayload::D3D11Texture`], use a zero-based `array_index` in
    /// `0..self.array_index()`.
    pub fn array_index(&self) -> u32 {
        self.slot.description.ArraySize
    }

    /// Returns the texture width in pixels from its D3D11 descriptor.
    ///
    /// This is the allocation width. A [`VideoFrame`] can request a different
    /// width only when the selected consumer explicitly scales the image, such
    /// as a software-fallback download into the encoder's configured size.
    pub fn width(&self) -> u32 {
        self.slot.description.Width
    }

    /// Returns the texture height in pixels from its D3D11 descriptor.
    ///
    /// This is the allocation height. A [`VideoFrame`] can request a different
    /// height only when the selected consumer explicitly scales the image, such
    /// as a software-fallback download into the encoder's configured size.
    pub fn height(&self) -> u32 {
        self.slot.description.Height
    }

    /// Returns the raw DXGI format from the D3D11 texture descriptor.
    ///
    /// Use [`texture_format`](Self::texture_format) when matching against the
    /// formats supported by this crate.
    pub fn format(&self) -> DXGI_FORMAT {
        self.slot.description.Format
    }

    /// Returns the recognized Nictus pixel format for this texture.
    ///
    /// # Panics
    ///
    /// Panics if the texture uses a DXGI format outside [`TextureFormat`].
    /// Nictus-owned pools only create the enumerated formats.
    pub fn texture_format(&self) -> TextureFormat {
        match self.slot.description.Format {
            DXGI_FORMAT_NV12 => TextureFormat::NV12,
            DXGI_FORMAT_R8G8B8A8_UNORM => TextureFormat::RGBA,
            DXGI_FORMAT_B8G8R8A8_UNORM => TextureFormat::BGRA,
            _ => unimplemented!("unsupported texture format"),
        }
    }
}

impl Drop for Texture {
    /// Releases the pool reservation represented by this lease.
    ///
    /// This runs only after the final `Arc<Texture>` owner is dropped. Other
    /// clones of the same lease continue to keep the reservation occupied.
    fn drop(&mut self) {
        self.slot
            .occupied
            .store(false, std::sync::atomic::Ordering::Release);
    }
}
