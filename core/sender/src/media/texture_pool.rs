//! Reusable native texture pool shared by capture and the raw-texture bridge.

use std::{
    collections::TryReserveError,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use parking_lot::Mutex;
use windows::Win32::Graphics::{
    Direct3D11::{
        D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_TEXTURE2D_DESC,
        D3D11_USAGE_DEFAULT, ID3D11Texture2D,
    },
    Dxgi::Common::DXGI_SAMPLE_DESC,
};

use crate::{
    convert::video::HardwareConverter,
    graphics::{Graphics, GraphicsError},
    media::{Texture, TextureFormat},
};

/// Default number of reusable NV12 textures in one capture or FFI session.
pub const DEFAULT_VIDEO_TEXTURE_POOL_CAPACITY: usize = 8;

pub(super) struct Slot {
    pub graphics: Arc<Graphics>,
    pub converter: Arc<Mutex<HardwareConverter>>,
    pub texture: ID3D11Texture2D,
    pub description: D3D11_TEXTURE2D_DESC,
    pub occupied: AtomicBool,
}

/// A fixed-size pool of reusable conversion targets.
///
/// [`TexturePool::prepare`] reserves a slot before conversion. The returned
/// [`Texture`] owns that reservation until its final `Arc` is dropped. Pools do
/// not wait for free storage: a full pool rejects new work so latency cannot
/// grow with queued frames.
pub struct TexturePool {
    converter: Arc<Mutex<HardwareConverter>>,
    graphics: Arc<Graphics>,
    width: u32,
    height: u32,
    format: TextureFormat,
    slots: Vec<Arc<Slot>>,
}

impl std::fmt::Debug for TexturePool {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TexturePool")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("format", &self.format)
            .field("capacity", &self.slots.len())
            .field("available", &self.available())
            .finish()
    }
}

impl TexturePool {
    /// Preallocates `count` reusable textures on `graphics`.
    ///
    /// `width`, `height`, and `count` must be non-zero. NV12 pools also require
    /// even dimensions. Every texture is a single-mip, single-sample,
    /// default-usage render-target/shader-resource resource.
    ///
    /// # Errors
    ///
    /// Invalid geometry or zero capacity returns
    /// [`GraphicsError::InvalidTextureSlotConfiguration`]. Device, converter,
    /// allocation, and Windows failures are returned as their corresponding
    /// [`GraphicsError`] variants.
    pub fn new(
        graphics: Arc<Graphics>,
        width: u32,
        height: u32,
        format: TextureFormat,
        count: usize,
    ) -> Result<Self, GraphicsError> {
        if width == 0 || height == 0 || count == 0 {
            return Err(GraphicsError::InvalidTextureSlotConfiguration);
        }
        if format == TextureFormat::NV12 && (!width.is_multiple_of(2) || !height.is_multiple_of(2))
        {
            return Err(GraphicsError::InvalidTextureSlotConfiguration);
        }

        let description = D3D11_TEXTURE2D_DESC {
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

        let converter = Arc::new(Mutex::new(HardwareConverter::new(graphics.clone())?));

        let mut slots = Vec::new();
        slots
            .try_reserve_exact(count)
            .map_err(|_: TryReserveError| GraphicsError::TextureCreationFailed)?;

        for _ in 0..count {
            let mut texture = None;
            unsafe {
                graphics
                    .device()
                    .CreateTexture2D(&description, None, Some(&mut texture))?;
            }

            let texture = texture.ok_or(GraphicsError::TextureCreationFailed)?;
            slots.push(Arc::new(Slot {
                graphics: graphics.clone(),
                converter: converter.clone(),
                occupied: AtomicBool::new(false),
                description,
                texture,
            }));
        }

        Ok(Self {
            converter,
            graphics,
            width,
            height,
            format,
            slots,
        })
    }

    /// Returns the shared graphics device used by all pooled textures.
    pub fn graphics(&self) -> &Arc<Graphics> {
        &self.graphics
    }

    /// Returns the width of every pooled texture in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Returns the height of every pooled texture in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Returns the pixel format of every pooled texture.
    pub fn format(&self) -> TextureFormat {
        self.format
    }

    /// Returns the fixed number of textures in the pool.
    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    /// Returns the number of slots not currently owned by a texture.
    ///
    /// The result is a snapshot used for diagnostics and may become stale
    /// immediately when another thread reserves or releases a slot.
    pub fn available(&self) -> usize {
        self.slots
            .iter()
            .filter(|slot| !slot.occupied.load(Ordering::Acquire))
            .count()
    }

    /// Reserves a slot and converts `source` into its texture.
    ///
    /// `Ok(None)` means every slot is owned by a live texture. The caller
    /// should drop the source frame instead of waiting. Conversion failures
    /// release the reservation before returning. Concurrent calls serialize
    /// access to the shared D3D11 Video Processor, and the shared immediate
    /// context is flushed after a successful conversion.
    pub fn prepare(&self, source: &ID3D11Texture2D) -> Result<Option<Arc<Texture>>, GraphicsError> {
        let Some(slot) = self.reserve() else {
            return Ok(None);
        };

        let texture = Texture::from_slot(slot);
        self.converter.lock().convert(source, texture.as_raw())?;

        unsafe {
            self.graphics.context().Flush();
        }

        Ok(Some(Arc::new(texture)))
    }

    fn reserve(&self) -> Option<Arc<Slot>> {
        for slot in &self.slots {
            if slot
                .occupied
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                return Some(slot.clone());
            }
        }

        None
    }
}
