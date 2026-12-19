//! Shared D3D11 texture leases and producer-owned storage.
//!
//! Capture pools and decoded-frame producers implement [`TextureStorage`]
//! internally. Callers work with the producer-independent [`Texture`] facade,
//! whose final clone releases the underlying slot or FFmpeg frame lease.

use std::{ffi::c_void, fmt, sync::Arc};

use windows::Win32::Graphics::{
    Direct3D11::ID3D11Texture2D,
    Dxgi::Common::{
        DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_FORMAT_R8G8B8A8_UNORM,
    },
};
use windows::core::Interface;

use crate::graphics::Graphics;

/// Pixel format accepted or produced by a graphics texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureFormat {
    /// 8-bit RGBA.
    RGBA,
    /// 8-bit BGRA.
    BGRA,
    /// 8-bit semi-planar NV12.
    NV12,
}

impl From<TextureFormat> for DXGI_FORMAT {
    fn from(format: TextureFormat) -> Self {
        match format {
            TextureFormat::BGRA => DXGI_FORMAT_B8G8R8A8_UNORM,
            TextureFormat::RGBA => DXGI_FORMAT_R8G8B8A8_UNORM,
            TextureFormat::NV12 => DXGI_FORMAT_NV12,
        }
    }
}

/// Immutable geometry and pixel-format metadata for one texture slice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TextureDesc {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) format: TextureFormat,
    pub(crate) array_index: u32,
    pub(crate) array_layers: u32,
}

/// One CPU-readable, row-pitch-aligned NV12 frame buffer produced from a
/// [`Texture`].
#[derive(Clone)]
pub struct FrameBuffer {
    /// Mapped NV12 bytes, including D3D11 row padding.
    pub data: Arc<[u8]>,
    /// Byte pitch of each luma and interleaved-chroma row.
    pub row_pitch: u32,
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
}

/// Internal storage and lifetime policy for one [`Texture`].
///
/// Implementations belong to the resource producer. The value must keep the
/// underlying D3D11 texture valid for the duration of its `Drop`.
pub(crate) trait TextureStorage: Send + Sync {
    /// Returns the shared device that owns the texture.
    fn graphics(&self) -> &Arc<Graphics>;

    /// Returns the underlying D3D11 texture.
    fn as_raw(&self) -> &ID3D11Texture2D;

    /// Returns the geometry and format of the selected texture slice.
    fn desc(&self) -> TextureDesc;
}

/// A retained D3D11 image shared by capture, encoding, decoding, and rendering.
///
/// Clones share one storage owner. The final clone releases the producer's
/// slot reservation or decoder frame lease, with the concrete ownership kept
/// private behind an internal storage trait.
#[derive(Clone)]
pub struct Texture {
    storage: Arc<dyn TextureStorage>,
}

impl Texture {
    pub(crate) fn from_storage(storage: Arc<dyn TextureStorage>) -> Self {
        Self { storage }
    }

    /// Returns the shared graphics device that owns this texture.
    pub fn graphics(&self) -> &Arc<Graphics> {
        self.storage.graphics()
    }

    /// Returns the underlying D3D11 texture.
    pub fn as_raw(&self) -> &ID3D11Texture2D {
        self.storage.as_raw()
    }

    /// Returns the native D3D11 texture pointer.
    pub fn raw_handle(&self) -> *mut c_void {
        self.storage.as_raw().as_raw().cast()
    }

    /// Returns the texture width in pixels.
    pub fn width(&self) -> u32 {
        self.storage.desc().width
    }

    /// Returns the texture height in pixels.
    pub fn height(&self) -> u32 {
        self.storage.desc().height
    }

    /// Returns the texture DXGI format.
    pub fn format(&self) -> DXGI_FORMAT {
        self.texture_format().into()
    }

    /// Returns the recognized Nictus texture format.
    pub fn texture_format(&self) -> TextureFormat {
        self.storage.desc().format
    }

    /// Returns the texture-array slice containing this image.
    pub fn array_index(&self) -> u32 {
        self.storage.desc().array_index
    }

    /// Returns the number of slices in the underlying texture array.
    pub fn array_layers(&self) -> u32 {
        self.storage.desc().array_layers
    }
}

impl fmt::Debug for Texture {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let desc = self.storage.desc();

        formatter
            .debug_struct("Texture")
            .field("width", &desc.width)
            .field("height", &desc.height)
            .field("format", &desc.format)
            .field("array_index", &desc.array_index)
            .field("array_layers", &desc.array_layers)
            .finish()
    }
}
