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
    media::{FrameBuffer, TextureFormat},
};

/// Low-level D3D11 texture resource shared behind [`Texture`].
///
/// This type owns the native COM texture, its shared [`Graphics`] device, and
/// its descriptor. The device also owns the converter used by explicit
/// conversion methods. This type owns no texture-pool reservation; the public
/// [`Texture`] wrapper keeps that lease separately when the resource came from
/// a pool.
pub struct NativeTexture {
    graphics: Arc<Graphics>,
    texture: ID3D11Texture2D,
    description: D3D11_TEXTURE2D_DESC,
}

impl NativeTexture {
    /// Wraps a native texture and reads its dimensions and format from D3D11.
    ///
    /// This takes ownership of `texture`'s COM reference and retains
    /// `graphics`, which also keeps the shared converter alive.
    pub fn from_native(graphics: Arc<Graphics>, texture: ID3D11Texture2D) -> Arc<Self> {
        let mut description = D3D11_TEXTURE2D_DESC::default();
        unsafe {
            texture.GetDesc(&mut description);
        }

        Arc::new(Self {
            graphics,
            texture,
            description,
        })
    }

    /// Returns the shared graphics device that owns this texture.
    ///
    /// The returned [`Arc`] keeps the device alive independently of this
    /// texture. Compare it with [`Arc::ptr_eq`] when checking whether a texture
    /// can be used directly with a hardware encoder or another GPU resource.
    pub fn graphics(&self) -> &Arc<Graphics> {
        &self.graphics
    }

    /// Returns a borrowed reference to the underlying D3D11 texture.
    ///
    /// This is a zero-copy COM reference: it does not increment the reference
    /// count and is valid only while this texture is alive. Use
    /// [`raw_handle`](Self::raw_handle) only at APIs that require an opaque
    /// pointer.
    pub fn as_raw(&self) -> &ID3D11Texture2D {
        &self.texture
    }

    /// Returns the borrowed native `ID3D11Texture2D` pointer.
    ///
    /// The pointer is valid only while this texture is alive. It does not own a
    /// COM reference, so the receiver must not call `Release` on it and must
    /// not retain it after the texture is dropped or returned to its pool.
    ///
    /// Prefer [`as_raw`](Self::as_raw) in Rust. This method exists for C ABI
    /// and external SDK boundaries that exchange opaque pointers.
    pub fn raw_handle(&self) -> *mut c_void {
        self.texture.as_raw().cast()
    }

    /// Converts and scales this texture directly into a caller-owned D3D11
    /// texture.
    ///
    /// The shared D3D11 Video Processor reads this texture, writes the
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
    /// CPU. Because it uses the shared converter, concurrent calls are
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
        if unsafe { target.GetDevice()? }.as_raw() != self.graphics.device().as_raw() {
            return Err(GraphicsError::DeviceMismatch);
        }

        self.graphics
            .converter()
            .lock()
            .convert(&self.texture, &target)?;

        unsafe {
            self.graphics.context().Flush();
        }

        Ok(())
    }

    /// Downloads or converts this texture into a CPU-readable NV12 snapshot.
    ///
    /// The operation has two paths:
    ///
    /// - BGRA and RGBA textures are scaled and converted to NV12 on the GPU, then
    ///   copied through a staging texture.
    /// - NV12 textures are copied from their full aligned allocation and
    ///   logically cropped to the requested visible dimensions.
    ///
    /// The staging bytes are copied once before the mapping is released, so the
    /// returned [`FrameBuffer`] does not retain a D3D11 mapping. Its data keeps
    /// the D3D11 row pitch and may include trailing depth-pitch padding. Use
    /// [`FrameBuffer::row_pitch`] to walk rows and do not interpret `data` as
    /// tightly packed `width * height * 3 / 2` bytes.
    ///
    /// `width` and `height` must be non-zero and even because the target is
    /// NV12. An NV12 texture must be at least that large; decoder surfaces may
    /// have larger hardware-aligned allocation dimensions.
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

        if self.texture_format() == TextureFormat::NV12 {
            if self.description.Width < width || self.description.Height < height {
                return Err(GraphicsError::InvalidSoftwareFrame);
            }

            let staging = {
                let mut texture = None;
                unsafe {
                    self.graphics.device().CreateTexture2D(
                        &D3D11_TEXTURE2D_DESC {
                            Width: self.description.Width,
                            Height: self.description.Height,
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
                self.graphics
                    .context()
                    .CopyResource(&staging, &self.texture);
            }

            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            unsafe {
                self.graphics
                    .context()
                    .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            }

            let row_pitch = mapped.RowPitch as usize;
            let width_usize = width as usize;
            let height_usize = height as usize;

            if row_pitch < width_usize || mapped.pData.is_null() {
                unsafe {
                    self.graphics.context().Unmap(&staging, 0);
                }

                return Err(GraphicsError::InvalidSoftwareFrame);
            }

            let required = row_pitch
                .checked_mul(height_usize)
                .and_then(|size| size.checked_add(row_pitch.checked_mul(height_usize / 2)?))
                .ok_or(GraphicsError::InvalidSoftwareFrame)?;
            let mapped_len = (mapped.DepthPitch as usize).max(required);
            let data = unsafe {
                let data =
                    std::slice::from_raw_parts(mapped.pData.cast::<u8>(), mapped_len).to_vec();

                self.graphics.context().Unmap(&staging, 0);

                data
            };

            return Ok(FrameBuffer {
                data: Arc::from(data.into_boxed_slice()),
                row_pitch: row_pitch as u32,
                width,
                height,
            });
        }

        let source = match self.texture_format() {
            TextureFormat::BGRA | TextureFormat::RGBA => {
                let target = {
                    let mut texture = None;
                    unsafe {
                        self.graphics.device().CreateTexture2D(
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

                self.graphics
                    .converter()
                    .lock()
                    .convert(&self.texture, &target)?;

                unsafe {
                    self.graphics.context().Flush();
                }

                target
            }
            TextureFormat::NV12 => unreachable!("NV12 was handled before conversion"),
        };

        let staging = {
            let mut texture = None;
            unsafe {
                self.graphics.device().CreateTexture2D(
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
            self.graphics.context().CopyResource(&staging, &source);
        }

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.graphics
                .context()
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        }

        let row_pitch = mapped.RowPitch as usize;
        let width_usize = width as usize;
        let height_usize = height as usize;
        if row_pitch < width_usize || mapped.pData.is_null() {
            unsafe {
                self.graphics.context().Unmap(&staging, 0);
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

            self.graphics.context().Unmap(&staging, 0);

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
        self.description.ArraySize
    }

    /// Returns the texture width in pixels from its D3D11 descriptor.
    ///
    /// This is the allocation width. A [`VideoFrame`] can request a different
    /// width only when the selected consumer explicitly scales the image, such
    /// as a software-fallback download into the encoder's configured size.
    pub fn width(&self) -> u32 {
        self.description.Width
    }

    /// Returns the texture height in pixels from its D3D11 descriptor.
    ///
    /// This is the allocation height. A [`VideoFrame`] can request a different
    /// height only when the selected consumer explicitly scales the image, such
    /// as a software-fallback download into the encoder's configured size.
    pub fn height(&self) -> u32 {
        self.description.Height
    }

    /// Returns the raw DXGI format from the D3D11 texture descriptor.
    ///
    /// Use [`texture_format`](Self::texture_format) when matching against the
    /// formats supported by this crate.
    pub fn format(&self) -> DXGI_FORMAT {
        self.description.Format
    }

    /// Returns the recognized Nictus pixel format for this texture.
    ///
    /// # Panics
    ///
    /// Panics if the texture uses a DXGI format outside [`TextureFormat`].
    /// Nictus-owned pools only create the enumerated formats.
    pub fn texture_format(&self) -> TextureFormat {
        match self.description.Format {
            DXGI_FORMAT_NV12 => TextureFormat::NV12,
            DXGI_FORMAT_R8G8B8A8_UNORM => TextureFormat::RGBA,
            DXGI_FORMAT_B8G8R8A8_UNORM => TextureFormat::BGRA,
            _ => unimplemented!("unsupported texture format"),
        }
    }
}
