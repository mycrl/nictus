//! NVIDIA RTX Video Super Resolution stage for the receiver renderer.

use std::{fmt, mem::ManuallyDrop, sync::Arc};

#[cfg(nictus_rtx_video)]
use std::path::{Path, PathBuf};

use thiserror::Error;
use windows::{
    Win32::{
        Foundation::RECT,
        Graphics::{
            Direct3D11::{
                D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_UNORDERED_ACCESS,
                D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
                D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
                D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
                D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
                D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D, ID3D11Texture2D,
                ID3D11VideoContext, ID3D11VideoContext1, ID3D11VideoDevice, ID3D11VideoProcessor,
                ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorInputView,
                ID3D11VideoProcessorOutputView,
            },
            Dxgi::Common::{
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_TYPE,
                DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
            },
        },
    },
    core::{BOOL, Interface},
};

use super::enhancement::VideoEnhancementQuality;
use crate::graphics::Graphics;

const PROCESSOR_FRAME_RATE: DXGI_RATIONAL = DXGI_RATIONAL {
    Numerator: 60,
    Denominator: 1,
};

struct InputProcessor {
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    width: u32,
    height: u32,
}

struct RgbaTexture {
    texture: ID3D11Texture2D,
    width: u32,
    height: u32,
}

/// One enhanced RGBA frame produced by the VSR stage.
pub(super) struct EnhancedFrame {
    pub(super) texture: ID3D11Texture2D,
    pub(super) width: u32,
    pub(super) height: u32,
}

/// Decoded texture and geometry passed into the VSR stage.
pub(super) struct EnhancementSource<'a> {
    pub(super) texture: &'a ID3D11Texture2D,
    pub(super) array_index: u32,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) color_space: DXGI_COLOR_SPACE_TYPE,
}

/// Failure while initializing or evaluating NVIDIA RTX Video enhancement.
#[derive(Debug, Error)]
pub(super) enum EnhancementError {
    #[error(transparent)]
    Windows(#[from] windows::core::Error),
    #[error("video enhancement dimensions are invalid")]
    InvalidFrame,
    #[error(transparent)]
    Native(#[from] NativeError),
}

/// Error reported by the optional NVIDIA native bridge.
#[derive(Debug)]
pub(super) struct NativeError {
    code: i32,
    message: String,
}

impl NativeError {
    fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for NativeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} (code {})", self.message, self.code)
    }
}

impl std::error::Error for NativeError {}

/// Optional NVIDIA RTX Video Super Resolution stage.
pub(super) struct RtxVideoEnhancer {
    native: native::Session,
    graphics: Arc<Graphics>,
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    video_context1: ID3D11VideoContext1,
    input_processor: Option<InputProcessor>,
    input_texture: Option<RgbaTexture>,
    output_texture: Option<RgbaTexture>,
}

impl RtxVideoEnhancer {
    /// Creates the enhancement session on the receiver's shared graphics device.
    pub(super) fn new(graphics: Arc<Graphics>) -> Result<Self, EnhancementError> {
        let native = native::Session::new(&graphics)?;
        let video_device = graphics.device().cast::<ID3D11VideoDevice>()?;
        let video_context = graphics.context().cast::<ID3D11VideoContext>()?;
        let video_context1 = graphics.context().cast::<ID3D11VideoContext1>()?;

        Ok(Self {
            native,
            graphics,
            video_device,
            video_context,
            video_context1,
            input_processor: None,
            input_texture: None,
            output_texture: None,
        })
    }

    /// Converts one decoded frame to RGBA and applies VSR to the target size.
    pub(super) fn evaluate(
        &mut self,
        source: EnhancementSource<'_>,
        target_size: (u32, u32),
        quality: VideoEnhancementQuality,
    ) -> Result<EnhancedFrame, EnhancementError> {
        let EnhancementSource {
            texture: source,
            array_index,
            width: source_width,
            height: source_height,
            color_space,
        } = source;
        let (output_width, output_height) = target_size;
        if source_width == 0
            || source_height == 0
            || output_width < source_width
            || output_height < source_height
        {
            return Err(EnhancementError::InvalidFrame);
        }

        Self::ensure_texture(
            &self.graphics,
            &mut self.input_texture,
            source_width,
            source_height,
        )?;
        Self::ensure_texture(
            &self.graphics,
            &mut self.output_texture,
            output_width,
            output_height,
        )?;
        self.ensure_input_processor(source_width, source_height)?;

        let input_texture = self
            .input_texture
            .as_ref()
            .ok_or(EnhancementError::InvalidFrame)?
            .texture
            .clone();
        let output_texture = self
            .output_texture
            .as_ref()
            .ok_or(EnhancementError::InvalidFrame)?
            .texture
            .clone();

        self.convert_input(
            source,
            array_index,
            source_width,
            source_height,
            color_space,
            &input_texture,
        )?;
        self.native.evaluate(
            &input_texture,
            &output_texture,
            (source_width, source_height),
            (output_width, output_height),
            quality,
        )?;

        Ok(EnhancedFrame {
            texture: output_texture,
            width: output_width,
            height: output_height,
        })
    }

    fn ensure_texture(
        graphics: &Graphics,
        slot: &mut Option<RgbaTexture>,
        width: u32,
        height: u32,
    ) -> Result<(), EnhancementError> {
        if slot
            .as_ref()
            .is_some_and(|texture| texture.width == width && texture.height == height)
        {
            return Ok(());
        }

        let mut texture = None;
        unsafe {
            graphics.device().CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: width,
                    Height: height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_RENDER_TARGET.0
                        | D3D11_BIND_SHADER_RESOURCE.0
                        | D3D11_BIND_UNORDERED_ACCESS.0) as u32,
                    CPUAccessFlags: 0,
                    MiscFlags: 0,
                },
                None,
                Some(&mut texture),
            )?;
        }

        *slot = Some(RgbaTexture {
            texture: texture.ok_or(EnhancementError::InvalidFrame)?,
            width,
            height,
        });
        Ok(())
    }

    fn ensure_input_processor(&mut self, width: u32, height: u32) -> Result<(), EnhancementError> {
        if self
            .input_processor
            .as_ref()
            .is_some_and(|processor| processor.width == width && processor.height == height)
        {
            return Ok(());
        }

        let description = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: PROCESSOR_FRAME_RATE,
            InputWidth: width,
            InputHeight: height,
            OutputFrameRate: PROCESSOR_FRAME_RATE,
            OutputWidth: width,
            OutputHeight: height,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        let enumerator = unsafe {
            self.video_device
                .CreateVideoProcessorEnumerator(&description)?
        };
        let processor = unsafe { self.video_device.CreateVideoProcessor(&enumerator, 0)? };

        self.input_processor = Some(InputProcessor {
            enumerator,
            processor,
            width,
            height,
        });
        Ok(())
    }

    fn convert_input(
        &self,
        source: &ID3D11Texture2D,
        source_array_index: u32,
        width: u32,
        height: u32,
        input_color_space: DXGI_COLOR_SPACE_TYPE,
        target: &ID3D11Texture2D,
    ) -> Result<(), EnhancementError> {
        let processor = self
            .input_processor
            .as_ref()
            .ok_or(EnhancementError::InvalidFrame)?;
        let input_view = Self::create_input_view(
            &self.video_device,
            &processor.enumerator,
            source,
            source_array_index,
        )?;
        let output_view =
            Self::create_output_view(&self.video_device, &processor.enumerator, target)?;
        let rect = RECT {
            left: 0,
            top: 0,
            right: width as i32,
            bottom: height as i32,
        };

        unsafe {
            self.video_context.VideoProcessorSetStreamFrameFormat(
                &processor.processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            self.video_context.VideoProcessorSetStreamSourceRect(
                &processor.processor,
                0,
                true,
                Some(&rect),
            );
            self.video_context.VideoProcessorSetStreamDestRect(
                &processor.processor,
                0,
                true,
                Some(&rect),
            );
            self.video_context1.VideoProcessorSetStreamColorSpace1(
                &processor.processor,
                0,
                input_color_space,
            );
            self.video_context1.VideoProcessorSetOutputColorSpace1(
                &processor.processor,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );
        }

        let stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: BOOL(1),
            pInputSurface: ManuallyDrop::new(Some(input_view)),
            ..Default::default()
        };
        let result = unsafe {
            self.video_context.VideoProcessorBlt(
                &processor.processor,
                &output_view,
                0,
                std::slice::from_ref(&stream),
            )
        };
        drop(ManuallyDrop::into_inner(stream.pInputSurface));
        result?;
        Ok(())
    }

    fn create_input_view(
        device: &ID3D11VideoDevice,
        enumerator: &ID3D11VideoProcessorEnumerator,
        texture: &ID3D11Texture2D,
        array_index: u32,
    ) -> Result<ID3D11VideoProcessorInputView, windows::core::Error> {
        let description = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: array_index,
                },
            },
        };
        let mut view = None;
        unsafe {
            device.CreateVideoProcessorInputView(
                texture,
                enumerator,
                &description,
                Some(&mut view),
            )?
        }

        view.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))
    }

    fn create_output_view(
        device: &ID3D11VideoDevice,
        enumerator: &ID3D11VideoProcessorEnumerator,
        texture: &ID3D11Texture2D,
    ) -> Result<ID3D11VideoProcessorOutputView, windows::core::Error> {
        let description = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut view = None;
        unsafe {
            device.CreateVideoProcessorOutputView(
                texture,
                enumerator,
                &description,
                Some(&mut view),
            )?
        }

        view.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))
    }
}

#[cfg(nictus_rtx_video)]
fn wide_null(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;

    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

#[cfg(nictus_rtx_video)]
fn app_data_path() -> PathBuf {
    let path = std::env::temp_dir().join("Nictus").join("rtx-video");
    let _ = std::fs::create_dir_all(&path);
    path
}

#[cfg(nictus_rtx_video)]
fn configured_runtime_dir() -> Option<PathBuf> {
    std::env::var_os("NICTUS_RTX_VIDEO_RUNTIME_DIR")
        .map(PathBuf::from)
        .or_else(|| option_env!("NICTUS_RTX_VIDEO_RUNTIME_DIR").map(PathBuf::from))
}

#[cfg(nictus_rtx_video)]
mod native {
    use std::{
        ffi::{CStr, c_char, c_int, c_void},
        ptr::null_mut,
    };

    use super::*;

    unsafe extern "C" {
        fn nictus_rtx_session_create(
            device: *mut c_void,
            context: *mut c_void,
            app_data_path: *const u16,
            runtime_dir: *const u16,
            out_session: *mut *mut c_void,
        ) -> c_int;
        fn nictus_rtx_session_evaluate(
            session: *mut c_void,
            input: *mut c_void,
            output: *mut c_void,
            input_width: u32,
            input_height: u32,
            output_width: u32,
            output_height: u32,
            quality: u32,
        ) -> c_int;
        fn nictus_rtx_session_destroy(session: *mut c_void);
        fn nictus_rtx_last_error() -> *const c_char;
    }

    /// One native NVIDIA VSR session.
    pub(super) struct Session {
        raw: *mut c_void,
    }

    // The native bridge serializes NGX operations and the renderer owns each
    // session on one thread at a time.
    unsafe impl Send for Session {}

    impl Session {
        pub(super) fn new(graphics: &Graphics) -> Result<Self, EnhancementError> {
            let app_path = wide_null(&app_data_path());
            let runtime_dir = configured_runtime_dir();
            let runtime_path = runtime_dir.as_deref().map(wide_null);
            let mut raw = null_mut();

            let code = unsafe {
                nictus_rtx_session_create(
                    graphics.device().as_raw().cast(),
                    graphics.context().as_raw().cast(),
                    app_path.as_ptr(),
                    runtime_path
                        .as_ref()
                        .map_or(std::ptr::null(), |path| path.as_ptr()),
                    &mut raw,
                )
            };
            if code != 0 || raw.is_null() {
                return Err(EnhancementError::Native(last_error(code)));
            }

            Ok(Self { raw })
        }

        pub(super) fn evaluate(
            &mut self,
            input: &ID3D11Texture2D,
            output: &ID3D11Texture2D,
            input_size: (u32, u32),
            output_size: (u32, u32),
            quality: VideoEnhancementQuality,
        ) -> Result<(), EnhancementError> {
            let (input_width, input_height) = input_size;
            let (output_width, output_height) = output_size;
            let code = unsafe {
                nictus_rtx_session_evaluate(
                    self.raw,
                    input.as_raw(),
                    output.as_raw(),
                    input_width,
                    input_height,
                    output_width,
                    output_height,
                    quality.ngx_level(),
                )
            };
            if code != 0 {
                return Err(EnhancementError::Native(last_error(code)));
            }

            Ok(())
        }
    }

    impl Drop for Session {
        fn drop(&mut self) {
            unsafe {
                nictus_rtx_session_destroy(self.raw);
            }
        }
    }

    fn last_error(code: i32) -> NativeError {
        let message = unsafe {
            let pointer = nictus_rtx_last_error();
            if pointer.is_null() {
                None
            } else {
                Some(CStr::from_ptr(pointer).to_string_lossy().into_owned())
            }
        };

        NativeError::new(
            code,
            message.unwrap_or_else(|| "unknown NVIDIA RTX Video error".to_owned()),
        )
    }
}

#[cfg(not(nictus_rtx_video))]
mod native {
    use super::*;

    pub(super) struct Session;

    impl Session {
        pub(super) fn new(_graphics: &Graphics) -> Result<Self, EnhancementError> {
            Err(EnhancementError::Native(NativeError::new(
                1,
                "NVIDIA RTX Video SDK was not enabled at build time; set NV_RTX_VIDEO_SDK",
            )))
        }

        pub(super) fn evaluate(
            &mut self,
            _input: &ID3D11Texture2D,
            _output: &ID3D11Texture2D,
            _input_size: (u32, u32),
            _output_size: (u32, u32),
            _quality: VideoEnhancementQuality,
        ) -> Result<(), EnhancementError> {
            Err(EnhancementError::Native(NativeError::new(
                1,
                "NVIDIA RTX Video SDK was not enabled at build time",
            )))
        }
    }
}
