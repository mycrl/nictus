//! Video format conversion.
//!
//! [`HardwareConverter`] performs D3D11 scaling and format conversion through
//! `ID3D11VideoProcessor`. [`SoftwareConverter`] turns row-padded NV12 into
//! FFmpeg I420 frames in system memory.

use std::{mem::ManuallyDrop, ptr::null_mut, sync::Arc};

use ffmpeg_sys_next::{
    AVFrame,
    AVPixelFormat::{AV_PIX_FMT_NV12, AV_PIX_FMT_YUV420P},
    SwsContext, av_frame_get_buffer, sws_freeContext, sws_getContext, sws_scale,
};

use windows::{
    Win32::{
        Foundation::RECT,
        Graphics::{
            Direct3D11::{
                D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ,
                D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV,
                D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
                D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT, D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT,
                D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
                D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
                D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_STREAM,
                D3D11_VIDEO_USAGE_PLAYBACK_NORMAL, D3D11_VPIV_DIMENSION_TEXTURE2D,
                D3D11_VPOV_DIMENSION_TEXTURE2D, ID3D11Texture2D, ID3D11VideoContext,
                ID3D11VideoContext1, ID3D11VideoDevice, ID3D11VideoProcessor,
                ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorEnumerator1,
                ID3D11VideoProcessorInputView, ID3D11VideoProcessorOutputView,
            },
            Dxgi::Common::{
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709, DXGI_FORMAT,
                DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_FORMAT_R8G8B8A8_UNORM,
                DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
            },
        },
    },
    core::{BOOL, Interface},
};

use crate::{
    graphics::Graphics,
    media::{FrameBuffer, Texture, TextureFormat},
};

const SWS_BILINEAR: i32 = 2;
const PROCESSOR_FRAME_RATE: DXGI_RATIONAL = DXGI_RATIONAL {
    Numerator: 60,
    Denominator: 1,
};

/// Errors returned by the D3D11 video processor wrapper.
#[derive(Debug, thiserror::Error)]
pub enum HardwareConverterError {
    /// The D3D11 video processor could not be initialized.
    #[error("D3D11 video converter creation failed: {0}")]
    Create(&'static str),

    /// The source and target textures could not be processed.
    #[error("D3D11 video conversion failed: {0}")]
    Convert(&'static str),
}

struct ProcessorState {
    enumerator: ID3D11VideoProcessorEnumerator1,
    processor: ID3D11VideoProcessor,
    input_width: u32,
    input_height: u32,
    output_width: u32,
    output_height: u32,
}

/// Reusable D3D11 scaling and format converter.
///
/// Supported input formats:
/// - `DXGI_FORMAT_B8G8R8A8_UNORM`
/// - `DXGI_FORMAT_R8G8B8A8_UNORM`
/// - `DXGI_FORMAT_R10G10B10A2_UNORM`
///
/// Supported output formats:
/// - `DXGI_FORMAT_B8G8R8A8_UNORM`
/// - `DXGI_FORMAT_R8G8B8A8_UNORM`
/// - `DXGI_FORMAT_NV12`
///
/// Textures must be single-mip, single-sample `D3D11_USAGE_DEFAULT`
/// resources. Source textures need shader-resource binding and target textures
/// need render-target binding.
///
/// A converter may move between threads while idle, but it is intentionally
/// not `Sync`. Call [`HardwareConverter::convert`] from only one thread at a
/// time.
///
/// # Example
///
/// ```no_run
/// use std::sync::Arc;
///
/// use nictus_core::{convert::video::HardwareConverter, graphics::Graphics};
/// # use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
/// # fn convert(
/// #     graphics: Arc<Graphics>,
/// #     source: &ID3D11Texture2D,
/// #     target: &ID3D11Texture2D,
/// # ) -> Result<(), Box<dyn std::error::Error>> {
/// let mut converter = HardwareConverter::new(graphics)?;
/// converter.convert(source, target)?;
/// # Ok(())
/// # }
/// ```
pub struct HardwareConverter {
    graphics: Arc<Graphics>,
    device: ID3D11VideoDevice,
    context: ID3D11VideoContext,
    context1: ID3D11VideoContext1,
    processor: Option<ProcessorState>,
}

// SAFETY: all mutable access goes through `&mut self`, so moving the converter
// transfers exclusive access to its D3D11 COM interfaces. The shared immediate
// context remains externally synchronized by `Graphics`.
unsafe impl Send for HardwareConverter {}

impl HardwareConverter {
    /// Creates a reusable converter on the shared [`Graphics`] device.
    ///
    /// The converter retains the device and creates no processor until the
    /// first conversion, when the required input/output geometry is known.
    /// Construction fails if the D3D11 device or immediate context does not
    /// expose the video interfaces required by this converter.
    pub fn new(graphics: Arc<Graphics>) -> Result<Self, HardwareConverterError> {
        let device = graphics
            .device()
            .cast::<ID3D11VideoDevice>()
            .map_err(|_| HardwareConverterError::Create("D3D11 video device is unavailable"))?;

        let context = graphics
            .context()
            .cast::<ID3D11VideoContext>()
            .map_err(|_| HardwareConverterError::Create("D3D11 video context is unavailable"))?;

        let context1 = graphics
            .context()
            .cast::<ID3D11VideoContext1>()
            .map_err(|_| HardwareConverterError::Create("D3D11.1 video context is unavailable"))?;

        Ok(Self {
            graphics,
            device,
            context,
            context1,
            processor: None,
        })
    }

    /// Returns the shared graphics device used by this converter.
    pub fn graphics(&self) -> &Arc<Graphics> {
        &self.graphics
    }

    /// Scales and converts `source` into `target`.
    ///
    /// Target dimensions and format are taken from `target`'s D3D11 descriptor,
    /// so a single call performs both scaling and format conversion. Both
    /// textures must be single-mip, single-sample default-usage resources in
    /// the supported formats, and NV12 targets must have even dimensions.
    ///
    /// The processor is recreated internally when the source or target
    /// geometry changes. Color conversion uses full-range BT.709 RGB and
    /// studio-range BT.709 NV12. On success, the operation has been recorded on
    /// the shared immediate context; the caller decides whether to flush it.
    pub fn convert(
        &mut self,
        source: &ID3D11Texture2D,
        target: &ID3D11Texture2D,
    ) -> Result<(), HardwareConverterError> {
        let source_desc = unsafe {
            let mut description = D3D11_TEXTURE2D_DESC::default();
            source.GetDesc(&mut description);
            description
        };

        let target_desc = unsafe {
            let mut description = D3D11_TEXTURE2D_DESC::default();
            target.GetDesc(&mut description);
            description
        };

        Self::validate_textures(&source_desc, &target_desc)?;
        self.ensure_processor(
            source_desc.Width,
            source_desc.Height,
            target_desc.Width,
            target_desc.Height,
        )?;

        let input_color_space = DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709;
        let output_color_space = match target_desc.Format {
            DXGI_FORMAT_NV12 => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            _ => DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
        };

        let processor = self
            .processor
            .as_ref()
            .ok_or(HardwareConverterError::Convert(
                "video processor state is unavailable",
            ))?;

        Self::check_format(
            &processor.enumerator,
            source_desc.Format,
            D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT,
        )?;

        Self::check_format(
            &processor.enumerator,
            target_desc.Format,
            D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT,
        )?;

        let supported = unsafe {
            processor.enumerator.CheckVideoProcessorFormatConversion(
                source_desc.Format,
                input_color_space,
                target_desc.Format,
                output_color_space,
            )
        }
        .map_err(|_| HardwareConverterError::Convert("format conversion check failed"))?;
        if !supported.as_bool() {
            return Err(HardwareConverterError::Convert(
                "source format or color space cannot be converted to the target",
            ));
        }

        let input_view = Self::create_input_view(&self.device, &processor.enumerator, source)?;
        let output_view = Self::create_output_view(&self.device, &processor.enumerator, target)?;

        let source_rect = Self::texture_rect(source_desc.Width, source_desc.Height)?;
        let target_rect = Self::texture_rect(target_desc.Width, target_desc.Height)?;
        unsafe {
            self.context.VideoProcessorSetStreamFrameFormat(
                &processor.processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );

            self.context.VideoProcessorSetStreamSourceRect(
                &processor.processor,
                0,
                true,
                Some(&source_rect),
            );

            self.context.VideoProcessorSetStreamDestRect(
                &processor.processor,
                0,
                true,
                Some(&target_rect),
            );

            self.context1.VideoProcessorSetStreamColorSpace1(
                &processor.processor,
                0,
                input_color_space,
            );

            self.context1
                .VideoProcessorSetOutputColorSpace1(&processor.processor, output_color_space);
        }

        let stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: BOOL(1),
            pInputSurface: ManuallyDrop::new(Some(input_view)),
            ..Default::default()
        };

        let result = unsafe {
            self.context.VideoProcessorBlt(
                &processor.processor,
                &output_view,
                0,
                std::slice::from_ref(&stream),
            )
        };

        let input_view = ManuallyDrop::into_inner(stream.pInputSurface);
        drop(input_view);

        result.map_err(|_| HardwareConverterError::Convert("video processor blit failed"))
    }

    fn validate_textures(
        source: &D3D11_TEXTURE2D_DESC,
        target: &D3D11_TEXTURE2D_DESC,
    ) -> Result<(), HardwareConverterError> {
        if source.Width == 0
            || source.Height == 0
            || target.Width == 0
            || target.Height == 0
            || source.MipLevels != 1
            || target.MipLevels != 1
            || source.SampleDesc.Count != 1
            || target.SampleDesc.Count != 1
            || source.Usage != D3D11_USAGE_DEFAULT
            || target.Usage != D3D11_USAGE_DEFAULT
            || !matches!(
                source.Format,
                DXGI_FORMAT_B8G8R8A8_UNORM
                    | DXGI_FORMAT_R8G8B8A8_UNORM
                    | DXGI_FORMAT_R10G10B10A2_UNORM
            )
            || !matches!(
                target.Format,
                DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_NV12
            )
        {
            return Err(HardwareConverterError::Convert(
                "unsupported texture format or resource flags",
            ));
        }

        if target.Format == DXGI_FORMAT_NV12
            && (!target.Width.is_multiple_of(2) || !target.Height.is_multiple_of(2))
        {
            return Err(HardwareConverterError::Convert(
                "NV12 target dimensions must be even",
            ));
        }

        Ok(())
    }

    fn ensure_processor(
        &mut self,
        input_width: u32,
        input_height: u32,
        output_width: u32,
        output_height: u32,
    ) -> Result<(), HardwareConverterError> {
        if self.processor.as_ref().is_some_and(|processor| {
            processor.input_width == input_width
                && processor.input_height == input_height
                && processor.output_width == output_width
                && processor.output_height == output_height
        }) {
            return Ok(());
        }

        let description = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: PROCESSOR_FRAME_RATE,
            InputWidth: input_width,
            InputHeight: input_height,
            OutputFrameRate: PROCESSOR_FRAME_RATE,
            OutputWidth: output_width,
            OutputHeight: output_height,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };

        let enumerator = unsafe { self.device.CreateVideoProcessorEnumerator(&description) }
            .map_err(|_| {
                HardwareConverterError::Create("video processor enumerator is unavailable")
            })?;

        let enumerator1 = enumerator
            .cast::<ID3D11VideoProcessorEnumerator1>()
            .map_err(|_| {
                HardwareConverterError::Create("D3D11.1 video processor enumerator is unavailable")
            })?;

        let processor = unsafe { self.device.CreateVideoProcessor(&enumerator1, 0) }
            .map_err(|_| HardwareConverterError::Create("video processor is unavailable"))?;

        self.processor = Some(ProcessorState {
            enumerator: enumerator1,
            processor,
            input_width,
            input_height,
            output_width,
            output_height,
        });

        Ok(())
    }

    fn check_format(
        enumerator: &ID3D11VideoProcessorEnumerator,
        format: DXGI_FORMAT,
        required: D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT,
    ) -> Result<(), HardwareConverterError> {
        let support = unsafe { enumerator.CheckVideoProcessorFormat(format) }
            .map_err(|_| HardwareConverterError::Convert("video processor format check failed"))?;
        if support & required.0 as u32 == 0 {
            return Err(HardwareConverterError::Convert(
                "video processor does not support the required texture format",
            ));
        }

        Ok(())
    }

    fn create_input_view(
        video_device: &ID3D11VideoDevice,
        enumerator: &ID3D11VideoProcessorEnumerator,
        texture: &ID3D11Texture2D,
    ) -> Result<ID3D11VideoProcessorInputView, HardwareConverterError> {
        let description = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: 0,
                },
            },
        };

        let mut view = None;
        unsafe {
            video_device.CreateVideoProcessorInputView(
                texture,
                enumerator,
                &description,
                Some(&mut view),
            )
        }
        .map_err(|_| {
            HardwareConverterError::Convert("failed to create video processor input view")
        })?;

        view.ok_or(HardwareConverterError::Convert(
            "video processor returned no input view",
        ))
    }

    fn create_output_view(
        video_device: &ID3D11VideoDevice,
        enumerator: &ID3D11VideoProcessorEnumerator,
        texture: &ID3D11Texture2D,
    ) -> Result<ID3D11VideoProcessorOutputView, HardwareConverterError> {
        let description = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };

        let mut view = None;
        unsafe {
            video_device.CreateVideoProcessorOutputView(
                texture,
                enumerator,
                &description,
                Some(&mut view),
            )
        }
        .map_err(|_| {
            HardwareConverterError::Convert("failed to create video processor output view")
        })?;

        view.ok_or(HardwareConverterError::Convert(
            "video processor returned no output view",
        ))
    }

    fn texture_rect(width: u32, height: u32) -> Result<RECT, HardwareConverterError> {
        let width = i32::try_from(width).map_err(|_| {
            HardwareConverterError::Convert("texture width exceeds processor range")
        })?;

        let height = i32::try_from(height).map_err(|_| {
            HardwareConverterError::Convert("texture height exceeds processor range")
        })?;

        Ok(RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        })
    }
}

/// Failure while allocating or downloading a [`Texture`] as NV12.
#[derive(Debug, thiserror::Error)]
pub enum TextureDownloadError {
    /// A Windows or Direct3D operation failed.
    #[error(transparent)]
    Windows(#[from] windows::core::Error),

    /// The D3D11 Video Processor conversion failed.
    #[error(transparent)]
    Converter(#[from] HardwareConverterError),

    /// Direct3D returned no staging texture.
    #[error("D3D11 texture creation returned no texture")]
    TextureCreationFailed,

    /// The texture and downloader use different shared graphics devices.
    #[error("texture belongs to a different D3D11 device")]
    DeviceMismatch,

    /// The requested download geometry or source layout is unsupported.
    #[error("texture cannot be downloaded with the requested geometry")]
    InvalidFrame,
}

/// Converts a [`Texture`] into a CPU-readable NV12 [`FrameBuffer`].
///
/// The downloader is bound to one [`Graphics`] device and rejects textures
/// from another device. BGRA and RGBA textures are converted and optionally
/// scaled on the GPU before download. NV12 textures can only be downloaded at
/// their existing dimensions.
pub struct TextureDownloader {
    graphics: Arc<Graphics>,
    converter: HardwareConverter,
}

impl TextureDownloader {
    /// Creates a downloader bound to the shared graphics device.
    ///
    /// Construction validates the D3D11 Video Processor interfaces. All
    /// textures passed to this downloader must belong to `graphics`.
    pub fn new(graphics: Arc<Graphics>) -> Result<Self, HardwareConverterError> {
        let converter = HardwareConverter::new(graphics.clone())?;

        Ok(Self {
            graphics,
            converter,
        })
    }

    /// Downloads `texture` and returns a detached NV12 snapshot.
    ///
    /// `width` and `height` must be non-zero and even. RGB inputs are scaled
    /// and converted into a temporary NV12 texture; NV12 inputs must already
    /// have these dimensions. The result preserves the staging texture's row
    /// pitch and may contain trailing depth-pitch padding.
    ///
    /// The GPU copy and CPU mapping are synchronizing operations and should be
    /// kept off latency-sensitive callbacks. A texture from another graphics
    /// device returns [`TextureDownloadError::DeviceMismatch`]; invalid
    /// geometry or an unsupported NV12 source size returns
    /// [`TextureDownloadError::InvalidFrame`].
    ///
    /// # Panics
    ///
    /// Panics if the texture has a DXGI format outside RGBA, BGRA, and NV12.
    pub fn download_nv12(
        &mut self,
        texture: &Texture,
        width: u32,
        height: u32,
    ) -> Result<FrameBuffer, TextureDownloadError> {
        if width == 0 || height == 0 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
            return Err(TextureDownloadError::InvalidFrame);
        }

        if !Arc::ptr_eq(texture.graphics(), &self.graphics) {
            return Err(TextureDownloadError::DeviceMismatch);
        }

        let (source, source_subresource) = match texture.texture_format() {
            TextureFormat::BGRA | TextureFormat::RGBA => {
                if texture.array_index() != 0 {
                    return Err(TextureDownloadError::InvalidFrame);
                }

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

                    texture.ok_or(TextureDownloadError::TextureCreationFailed)?
                };

                self.converter.convert(texture.as_raw(), &target)?;

                unsafe {
                    self.graphics.context().Flush();
                }

                (target, 0)
            }
            TextureFormat::NV12 if texture.width() == width && texture.height() == height => {
                (texture.as_raw().clone(), texture.array_index())
            }
            TextureFormat::NV12 => return Err(TextureDownloadError::InvalidFrame),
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

            texture.ok_or(TextureDownloadError::TextureCreationFailed)?
        };

        unsafe {
            self.graphics.context().CopySubresourceRegion(
                &staging,
                0,
                0,
                0,
                0,
                &source,
                source_subresource,
                None,
            );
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

            return Err(TextureDownloadError::InvalidFrame);
        }

        let required = row_pitch
            .checked_mul(height_usize)
            .and_then(|size| size.checked_add(row_pitch.checked_mul(height_usize / 2)?))
            .ok_or(TextureDownloadError::InvalidFrame)?;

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
}

/// Failure while creating or using a [`SoftwareConverter`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SoftwareConverterError {
    /// The dimensions are not valid 4:2:0 geometry, or FFmpeg could not create
    /// the pixel converter.
    #[error("failed to create the software pixel converter")]
    Create,

    /// FFmpeg could not allocate the destination frame.
    #[error("failed to allocate the destination frame")]
    Frame,

    /// The source pitch or length is invalid, or FFmpeg rejected the
    /// conversion.
    #[error("failed to convert NV12 to I420")]
    Convert,
}

/// Reusable CPU-side NV12 to I420 converter for one fixed frame size.
///
/// This is the software-encoder path for frames that originate as D3D11 NV12
/// textures. Construct one converter per stream and reuse it for every frame
/// with the same dimensions; the wrapped FFmpeg `SwsContext` is retained until
/// the converter is dropped.
///
/// The input is tightly arranged as one NV12 image:
///
/// - the Y plane has `height` rows;
/// - the interleaved U/V plane immediately follows the Y plane and has `height
///   / 2` rows;
/// - each row occupies `row_pitch` bytes, so the required source length is
///   `row_pitch * (height + height / 2)`;
/// - `row_pitch` may exceed the visible width and is preserved while sampling.
///
/// The destination [`AVFrame`] is allocated with I420 planes and 32-byte
/// alignment by [`Self::convert`]. The converter does not retain either the
/// source buffer or the destination frame.
///
/// The converter is intentionally not `Sync`. Call [`Self::convert`] from only
/// one thread at a time.
pub struct SoftwareConverter {
    context: *mut SwsContext,
    width: i32,
    height: i32,
}

impl SoftwareConverter {
    /// Creates a converter for frames with `width` and `height`.
    ///
    /// Both dimensions must be non-zero, even, and representable as `i32`,
    /// because NV12 is a 4:2:0 format.
    ///
    /// ```no_run
    /// use nictus_core::convert::video::SoftwareConverter;
    ///
    /// let converter = SoftwareConverter::new(1920, 1080)?;
    /// # Ok::<(), nictus_core::convert::video::SoftwareConverterError>(())
    /// ```
    pub fn new(width: u32, height: u32) -> Result<Self, SoftwareConverterError> {
        if width == 0
            || height == 0
            || width > i32::MAX as u32
            || height > i32::MAX as u32
            || !width.is_multiple_of(2)
            || !height.is_multiple_of(2)
        {
            return Err(SoftwareConverterError::Create);
        }

        let width = width as i32;
        let height = height as i32;
        let context = unsafe {
            sws_getContext(
                width,
                height,
                AV_PIX_FMT_NV12,
                width,
                height,
                AV_PIX_FMT_YUV420P,
                SWS_BILINEAR,
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };

        if context.is_null() {
            return Err(SoftwareConverterError::Create);
        }

        Ok(Self {
            context,
            width,
            height,
        })
    }

    /// Converts one NV12 image into `frame` as I420.
    ///
    /// `data` must contain at least
    /// `row_pitch * (height + height / 2)` bytes, and `row_pitch` must be at
    /// least the configured width. `frame` must have no live buffers before
    /// the call. FFmpeg allocates new I420 destination planes in `frame`; the
    /// caller owns that allocation and must release it with `av_frame_unref`
    /// or `av_frame_free`, including after a conversion error.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use ffmpeg_sys_next::AVFrame;
    /// use nictus_core::convert::video::SoftwareConverter;
    ///
    /// fn convert_frame(
    ///     converter: &mut SoftwareConverter,
    ///     frame: &mut AVFrame,
    ///     nv12: &[u8],
    /// ) -> Result<(), nictus_core::convert::video::SoftwareConverterError> {
    ///     converter.convert(frame, nv12, 1920)
    /// }
    /// ```
    pub fn convert(
        &mut self,
        frame: &mut AVFrame,
        data: &[u8],
        row_pitch: u32,
    ) -> Result<(), SoftwareConverterError> {
        let row_pitch = i32::try_from(row_pitch).map_err(|_| SoftwareConverterError::Convert)?;
        let luma_size = (row_pitch as usize)
            .checked_mul(self.height as usize)
            .ok_or(SoftwareConverterError::Convert)?;

        let required = luma_size
            .checked_add(luma_size / 2)
            .ok_or(SoftwareConverterError::Convert)?;

        if row_pitch < self.width || data.len() < required {
            return Err(SoftwareConverterError::Convert);
        }

        let source_data = [
            data.as_ptr(),
            unsafe { data.as_ptr().add(luma_size) },
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
        ];

        let source_strides = [row_pitch, row_pitch, 0, 0, 0, 0, 0, 0];

        self.convert_planes(frame, &source_data, &source_strides)
    }

    /// Converts an FFmpeg NV12 frame into `frame` as I420.
    ///
    /// The source frame may use separate Y and interleaved-U/V pointers, as
    /// returned by software and hardware-frame transfers in FFmpeg. Its
    /// dimensions and pixel format must match this converter, and both plane
    /// pointers must be valid for their pitch and height. `frame` has the same
    /// unreferenced-destination requirement as [`Self::convert`].
    pub fn convert_frame(
        &mut self,
        frame: &mut AVFrame,
        source: &AVFrame,
    ) -> Result<(), SoftwareConverterError> {
        if source.format != AV_PIX_FMT_NV12 as i32
            || source.width != self.width
            || source.height != self.height
            || source.data[0].is_null()
            || source.data[1].is_null()
            || source.linesize[0] < self.width
            || source.linesize[1] < self.width
        {
            return Err(SoftwareConverterError::Convert);
        }

        let source_data = [
            source.data[0].cast_const(),
            source.data[1].cast_const(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
        ];

        self.convert_planes(frame, &source_data, &source.linesize)
    }

    fn convert_planes(
        &mut self,
        frame: &mut AVFrame,
        source_data: &[*const u8; 8],
        source_strides: &[i32; 8],
    ) -> Result<(), SoftwareConverterError> {
        frame.format = AV_PIX_FMT_YUV420P as i32;
        frame.width = self.width;
        frame.height = self.height;
        if unsafe { av_frame_get_buffer(frame, 32) } < 0 {
            return Err(SoftwareConverterError::Frame);
        }

        if unsafe {
            sws_scale(
                self.context,
                source_data.as_ptr(),
                source_strides.as_ptr(),
                0,
                self.height,
                frame.data.as_mut_ptr(),
                frame.linesize.as_mut_ptr(),
            )
        } != self.height
        {
            return Err(SoftwareConverterError::Convert);
        }

        Ok(())
    }
}

impl Drop for SoftwareConverter {
    fn drop(&mut self) {
        unsafe {
            sws_freeContext(self.context);
        }
    }
}
