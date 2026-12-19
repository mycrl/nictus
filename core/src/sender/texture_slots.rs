//! Reusable sender-side texture slots.
//!
//! The pool owns only free slots. A checked-out slot is owned by a private
//! storage lease and returns to the pool when the final [`Texture`]
//! clone is dropped.

use std::{
    collections::TryReserveError,
    sync::{Arc, Weak},
};

use parking_lot::Mutex;
use thiserror::Error;
use windows::Win32::Graphics::{
    Direct3D11::{
        D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_TEXTURE2D_DESC,
        D3D11_USAGE_DEFAULT, ID3D11Texture2D,
    },
    Dxgi::Common::DXGI_SAMPLE_DESC,
};

use crate::{
    convert::video::{HardwareConverter, HardwareConverterError},
    graphics::{Graphics, Texture, TextureDesc, TextureFormat, TextureStorage},
};

/// Default number of reusable NV12 textures in one capture pipeline.
pub const DEFAULT_VIDEO_SLOT_COUNT: usize = 8;

/// Failure while allocating or preparing one sender texture slot.
#[derive(Debug, Error)]
pub enum TextureSlotsError {
    /// Dimensions, format, or slot count are invalid.
    #[error("invalid texture-slot configuration")]
    InvalidConfiguration,

    /// The slot list could not reserve its fixed capacity.
    #[error("failed to allocate texture-slot storage")]
    Allocation,

    /// Direct3D returned no texture after a successful creation call.
    #[error("D3D11 texture creation returned no texture")]
    TextureCreationFailed,

    /// A Windows or Direct3D API call failed.
    #[error(transparent)]
    Windows(#[from] windows::core::Error),

    /// The GPU image converter failed.
    #[error(transparent)]
    Converter(#[from] HardwareConverterError),
}

struct Slot {
    graphics: Arc<Graphics>,
    texture: ID3D11Texture2D,
    desc: TextureDesc,
}

struct PooledTexture {
    slot: Option<Arc<Slot>>,
    free: Weak<Mutex<Vec<Arc<Slot>>>>,
}

impl PooledTexture {
    fn slot(&self) -> &Slot {
        self.slot
            .as_deref()
            .expect("a live pooled texture always owns its slot")
    }
}

impl TextureStorage for PooledTexture {
    fn graphics(&self) -> &Arc<Graphics> {
        &self.slot().graphics
    }

    fn as_raw(&self) -> &ID3D11Texture2D {
        &self.slot().texture
    }

    fn desc(&self) -> TextureDesc {
        self.slot().desc
    }
}

impl Drop for PooledTexture {
    fn drop(&mut self) {
        let Some(slot) = self.slot.take() else {
            return;
        };

        if let Some(free) = self.free.upgrade() {
            free.lock().push(slot);
        }
    }
}

/// A fixed-size pool of reusable conversion targets.
///
/// [`TextureSlots::prepare`] reserves a slot before conversion. The returned
/// [`Texture`] owns that reservation until its final clone is dropped.
pub struct TextureSlots {
    converter: Arc<Mutex<HardwareConverter>>,
    graphics: Arc<Graphics>,
    width: u32,
    height: u32,
    format: TextureFormat,
    capacity: usize,
    free: Arc<Mutex<Vec<Arc<Slot>>>>,
}

impl std::fmt::Debug for TextureSlots {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TextureSlots")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("format", &self.format)
            .field("capacity", &self.capacity)
            .field("available", &self.available())
            .finish()
    }
}

impl TextureSlots {
    /// Preallocates `count` reusable textures.
    pub fn new(
        graphics: Arc<Graphics>,
        width: u32,
        height: u32,
        format: TextureFormat,
        count: usize,
    ) -> Result<Self, TextureSlotsError> {
        if width == 0 || height == 0 || count == 0 {
            return Err(TextureSlotsError::InvalidConfiguration);
        }

        if format == TextureFormat::NV12 && (!width.is_multiple_of(2) || !height.is_multiple_of(2))
        {
            return Err(TextureSlotsError::InvalidConfiguration);
        }

        let raw_description = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: format.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };

        let desc = TextureDesc {
            width,
            height,
            format,
            array_index: 0,
            array_layers: 1,
        };

        let converter = Arc::new(Mutex::new(HardwareConverter::new(graphics.clone())?));

        let mut free = Vec::new();
        free.try_reserve_exact(count)
            .map_err(|_: TryReserveError| TextureSlotsError::Allocation)?;

        for _ in 0..count {
            let mut texture = None;
            unsafe {
                graphics
                    .device()
                    .CreateTexture2D(&raw_description, None, Some(&mut texture))?;
            }

            let texture = texture.ok_or(TextureSlotsError::TextureCreationFailed)?;
            free.push(Arc::new(Slot {
                graphics: graphics.clone(),
                texture,
                desc,
            }));
        }

        Ok(Self {
            converter,
            graphics,
            width,
            height,
            format,
            capacity: count,
            free: Arc::new(Mutex::new(free)),
        })
    }

    /// Returns the shared graphics device used by all slots.
    pub fn graphics(&self) -> &Arc<Graphics> {
        &self.graphics
    }

    /// Returns the target width.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Returns the target height.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Returns the target format.
    pub fn format(&self) -> TextureFormat {
        self.format
    }

    /// Returns the total number of slots.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Returns the number of slots not currently owned by a texture.
    pub fn available(&self) -> usize {
        self.free.lock().len()
    }

    /// Reserves a slot and renders `source` into it.
    ///
    /// `Ok(None)` means every slot is owned by a live texture. The caller
    /// should drop the source frame instead of waiting.
    pub fn prepare(&self, source: &ID3D11Texture2D) -> Result<Option<Texture>, TextureSlotsError> {
        let Some(slot) = self.free.lock().pop() else {
            return Ok(None);
        };

        let texture = Texture::from_storage(Arc::new(PooledTexture {
            slot: Some(slot),
            free: Arc::downgrade(&self.free),
        }));

        self.converter.lock().convert(source, texture.as_raw())?;

        unsafe {
            self.graphics.context().Flush();
        }

        Ok(Some(texture))
    }
}
