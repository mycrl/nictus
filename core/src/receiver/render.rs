//! Receiver-owned D3D11 presentation for decoded video frames.
//!
//! Hardware-decoded D3D11VA textures are converted and scaled by the D3D11
//! video processor directly into the DXGI swap-chain back buffer. Software
//! I420 frames are uploaded as BGRA and use the same presentation path.

use std::{ffi::c_void, mem::ManuallyDrop, sync::Arc};

use thiserror::Error;
use windows::{
    Win32::{
        Foundation::{HWND, RECT},
        Graphics::{
            Direct3D11::{
                D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_WRITE, D3D11_MAP_WRITE_DISCARD,
                D3D11_MAPPED_SUBRESOURCE, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC,
                D3D11_USAGE_DYNAMIC, D3D11_VIDEO_COLOR, D3D11_VIDEO_COLOR_0,
                D3D11_VIDEO_COLOR_RGBA, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
                D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
                D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_STREAM,
                D3D11_VIDEO_USAGE_PLAYBACK_NORMAL, D3D11_VPIV_DIMENSION_TEXTURE2D,
                D3D11_VPOV_DIMENSION_TEXTURE2D, ID3D11RenderTargetView, ID3D11Texture2D,
                ID3D11VideoContext, ID3D11VideoContext1, ID3D11VideoDevice, ID3D11VideoProcessor,
                ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorInputView,
                ID3D11VideoProcessorOutputView,
            },
            Dxgi::{
                Common::{
                    DXGI_ALPHA_MODE_IGNORE, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                    DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709, DXGI_FORMAT_B8G8R8A8_UNORM,
                    DXGI_FORMAT_UNKNOWN, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
                },
                DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
                DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice,
                IDXGIFactory2, IDXGIOutput, IDXGISwapChain1,
            },
        },
    },
    core::{BOOL, Interface},
};
use winit::{
    dpi::PhysicalSize, platform::windows::WindowExtWindows, raw_window_handle::RawWindowHandle,
    window::Window,
};

use crate::{
    codec::{DecodedVideoFrame, DecodedVideoFramePayload},
    graphics::{Graphics, TextureFormat},
};

mod enhancement;
mod rtx_video;

pub use enhancement::{VideoEnhancementConfig, VideoEnhancementQuality, VideoEnhancementState};
use rtx_video::{EnhancementError, EnhancementSource, RtxVideoEnhancer};

const PROCESSOR_FRAME_RATE: DXGI_RATIONAL = DXGI_RATIONAL {
    Numerator: 60,
    Denominator: 1,
};

/// Failure while initializing or using the core video renderer.
#[derive(Debug, Error)]
pub enum RenderError {
    /// A Windows or Direct3D API call failed.
    #[error(transparent)]
    Windows(#[from] windows::core::Error),
    /// The supplied window does not expose a Win32 window handle.
    #[error("the supplied window does not expose a Win32 handle")]
    WindowHandleUnavailable,
    /// The selected D3D11 device cannot provide video processing.
    #[error("the selected D3D11 device does not support the video processor")]
    VideoProcessorUnavailable,
    /// A decoded frame belongs to another graphics device.
    #[error("decoded frame belongs to a different D3D11 device")]
    DeviceMismatch,
    /// A decoded frame has invalid dimensions, format, or plane data.
    #[error("decoded frame data is invalid")]
    InvalidFrame,
    /// The swap-chain back buffer could not be obtained.
    #[error("the swap-chain back buffer is unavailable")]
    SurfaceUnavailable,
    /// A software upload texture could not be created.
    #[error("the software video texture could not be created")]
    TextureUnavailable,
}

/// Result type used by the core renderer.
pub type Result<T> = std::result::Result<T, RenderError>;

struct VideoProcessorState {
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    input_width: u32,
    input_height: u32,
    output_width: u32,
    output_height: u32,
}

struct SoftwareTexture {
    texture: ID3D11Texture2D,
    width: u32,
    height: u32,
}

enum EnhancementRenderError {
    Render(RenderError),
    Enhancement(EnhancementError),
}

impl From<RenderError> for EnhancementRenderError {
    fn from(error: RenderError) -> Self {
        Self::Render(error)
    }
}

impl From<EnhancementError> for EnhancementRenderError {
    fn from(error: EnhancementError) -> Self {
        Self::Enhancement(error)
    }
}

impl std::fmt::Display for EnhancementRenderError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Render(error) => error.fmt(formatter),
            Self::Enhancement(error) => error.fmt(formatter),
        }
    }
}

/// Core-owned D3D11 renderer backed by a shared decoded-frame device.
pub struct ReceiverRenderer {
    graphics: Arc<Graphics>,
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    video_context1: ID3D11VideoContext1,
    swap_chain: IDXGISwapChain1,
    backbuffer_view: Option<ID3D11RenderTargetView>,
    output_view: Option<ID3D11VideoProcessorOutputView>,
    processor: Option<VideoProcessorState>,
    software_texture: Option<SoftwareTexture>,
    enhancement_config: VideoEnhancementConfig,
    enhancement_state: VideoEnhancementState,
    video_enhancer: Option<RtxVideoEnhancer>,
    width: u32,
    height: u32,
    window: Arc<Window>,
}

impl ReceiverRenderer {
    /// Creates a D3D11 renderer on the device shared with the decoder.
    pub fn new(window: Arc<Window>, graphics: Arc<Graphics>) -> Result<Self> {
        let video_device = graphics
            .device()
            .cast::<ID3D11VideoDevice>()
            .map_err(|_| RenderError::VideoProcessorUnavailable)?;
        let video_context = graphics
            .context()
            .cast::<ID3D11VideoContext>()
            .map_err(|_| RenderError::VideoProcessorUnavailable)?;
        let video_context1 = graphics
            .context()
            .cast::<ID3D11VideoContext1>()
            .map_err(|_| RenderError::VideoProcessorUnavailable)?;

        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);
        let swap_chain = Self::create_swap_chain(&graphics, &window, width, height)?;
        let backbuffer_view = Self::create_backbuffer_view(&graphics, &swap_chain)?;

        Ok(Self {
            graphics,
            video_device,
            video_context,
            video_context1,
            swap_chain,
            backbuffer_view: Some(backbuffer_view),
            output_view: None,
            processor: None,
            software_texture: None,
            enhancement_config: VideoEnhancementConfig::default(),
            enhancement_state: VideoEnhancementState::Disabled,
            video_enhancer: None,
            width,
            height,
            window,
        })
    }

    /// Returns the D3D11 device shared with the receiver decoder.
    pub fn graphics(&self) -> Arc<Graphics> {
        Arc::clone(&self.graphics)
    }

    /// Returns the window that owns the rendering surface.
    pub fn window(&self) -> &Arc<Window> {
        &self.window
    }

    /// Resizes the swap-chain back buffer after a window resize.
    pub fn resize(&mut self, size: PhysicalSize<u32>) {
        if size.width == 0 || size.height == 0 {
            return;
        }

        let width = size.width.max(1);
        let height = size.height.max(1);
        if width == self.width && height == self.height {
            return;
        }

        self.output_view = None;
        self.processor = None;
        self.backbuffer_view = None;
        unsafe {
            self.graphics.context().Flush();
        }

        let result = unsafe {
            self.swap_chain.ResizeBuffers(
                0,
                width,
                height,
                DXGI_FORMAT_UNKNOWN,
                DXGI_SWAP_CHAIN_FLAG(0),
            )
        };

        if let Err(error) = result {
            tracing::error!(target: "render", %error, "failed to resize D3D11 swap chain");

            return;
        }

        match Self::create_backbuffer_view(&self.graphics, &self.swap_chain) {
            Ok(view) => {
                self.backbuffer_view = Some(view);
                self.width = width;
                self.height = height;
            }
            Err(error) => {
                tracing::error!(
                    target: "render",
                    %error,
                    "failed to recreate D3D11 back-buffer view"
                );
            }
        }
    }

    /// Presents one decoded frame, or clears the window when no frame is
    /// available yet.
    pub fn render(&mut self, frame: Option<&DecodedVideoFrame>) -> Result<()> {
        if let Some(frame) = frame {
            self.render_frame(frame)?;
        } else {
            self.clear_black()?;
        }

        let present = unsafe { self.swap_chain.Present(0, DXGI_PRESENT(0)) };
        present.ok()?;
        Ok(())
    }

    /// Requests a redraw on the renderer's window.
    pub fn request_redraw(&self) {
        self.window.request_redraw();
    }

    /// Enables or disables NVIDIA RTX Video Super Resolution.
    ///
    /// Enabling is lazy: the NVIDIA SDK is initialized the first time this
    /// method is called with an enabled configuration. Disabling stops applying
    /// enhancement without reconstructing the receiver or decoder. If the SDK
    /// cannot be initialized, or the GPU and driver do not support VSR, the
    /// state is [`VideoEnhancementState::Unavailable`] and rendering continues
    /// through the normal D3D11 video processor path.
    ///
    /// ```no_run
    /// use nictus_core::receiver::render::{
    ///     ReceiverRenderer, VideoEnhancementConfig, VideoEnhancementQuality,
    ///     VideoEnhancementState,
    /// };
    ///
    /// fn enable(renderer: &mut ReceiverRenderer) {
    ///     let state = renderer.set_video_enhancement(VideoEnhancementConfig::enabled(
    ///         VideoEnhancementQuality::Medium,
    ///     ));
    ///     assert_ne!(state, VideoEnhancementState::Disabled);
    /// }
    /// ```
    pub fn set_video_enhancement(
        &mut self,
        config: VideoEnhancementConfig,
    ) -> VideoEnhancementState {
        self.enhancement_config = config;
        if !config.enabled {
            self.enhancement_state = VideoEnhancementState::Disabled;
            return self.enhancement_state;
        }

        if self.video_enhancer.is_none() {
            match RtxVideoEnhancer::new(Arc::clone(&self.graphics)) {
                Ok(enhancer) => self.video_enhancer = Some(enhancer),
                Err(error) => {
                    tracing::warn!(
                        target: "render.rtx_video",
                        %error,
                        "NVIDIA RTX Video enhancement is unavailable"
                    );
                    self.enhancement_state = VideoEnhancementState::Unavailable;
                    return self.enhancement_state;
                }
            }
        }

        self.enhancement_state = VideoEnhancementState::Active;
        self.enhancement_state
    }

    /// Returns the current receiver enhancement state.
    pub fn video_enhancement_state(&self) -> VideoEnhancementState {
        self.enhancement_state
    }

    fn create_swap_chain(
        graphics: &Graphics,
        window: &Window,
        width: u32,
        height: u32,
    ) -> Result<IDXGISwapChain1> {
        // SAFETY: The renderer retains `Arc<Window>` until the swap chain is
        // released, and DXGI is allowed to create and present the swap chain
        // from the session worker while that HWND remains alive.
        let raw_handle = unsafe { window.window_handle_any_thread() }
            .map_err(|_| RenderError::WindowHandleUnavailable)?
            .as_raw();
        let RawWindowHandle::Win32(handle) = raw_handle else {
            return Err(RenderError::WindowHandleUnavailable);
        };
        let hwnd = HWND(handle.hwnd.get() as *mut c_void);

        let dxgi_device = graphics.device().cast::<IDXGIDevice>()?;
        let adapter = unsafe { dxgi_device.GetAdapter()? };
        let factory = unsafe { adapter.GetParent::<IDXGIFactory2>()? };
        let description = DXGI_SWAP_CHAIN_DESC1 {
            Width: width,
            Height: height,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            ..Default::default()
        };

        let swap_chain = unsafe {
            factory.CreateSwapChainForHwnd(
                graphics.device(),
                hwnd,
                &description,
                None,
                None::<&IDXGIOutput>,
            )?
        };

        Ok(swap_chain)
    }

    fn create_backbuffer_view(
        graphics: &Graphics,
        swap_chain: &IDXGISwapChain1,
    ) -> Result<ID3D11RenderTargetView> {
        let backbuffer: ID3D11Texture2D = unsafe { swap_chain.GetBuffer(0)? };
        let mut view = None;
        unsafe {
            graphics
                .device()
                .CreateRenderTargetView(&backbuffer, None, Some(&mut view))?;
        }

        view.ok_or(RenderError::SurfaceUnavailable)
    }

    fn render_frame(&mut self, frame: &DecodedVideoFrame) -> Result<()> {
        if frame.width == 0 || frame.height == 0 {
            return Err(RenderError::InvalidFrame);
        }

        if self.enhancement_config.enabled && self.video_enhancer.is_some() {
            let (target_width, target_height) =
                aspect_fit_size(frame.width, frame.height, self.width, self.height);
            if target_width >= frame.width && target_height >= frame.height {
                match self.render_enhanced_frame(
                    frame,
                    target_width,
                    target_height,
                    self.enhancement_config.quality,
                ) {
                    Ok(()) => return Ok(()),
                    Err(error) => {
                        tracing::warn!(
                            target: "render.rtx_video",
                            %error,
                            "NVIDIA RTX Video enhancement failed; falling back to D3D11 presentation"
                        );
                        self.video_enhancer = None;
                        self.enhancement_state = VideoEnhancementState::Unavailable;
                    }
                }
            }
        }

        self.render_direct_frame(frame)
    }

    fn render_direct_frame(&mut self, frame: &DecodedVideoFrame) -> Result<()> {
        self.ensure_processor(frame.width, frame.height)?;
        self.ensure_output_view()?;

        match &frame.payload {
            DecodedVideoFramePayload::D3D11(texture) => {
                if !Arc::ptr_eq(texture.graphics(), &self.graphics) {
                    return Err(RenderError::DeviceMismatch);
                }
                if texture.texture_format() != TextureFormat::NV12 {
                    return Err(RenderError::InvalidFrame);
                }

                let input_view = self.create_input_view(texture.as_raw(), texture.array_index())?;
                self.blit(
                    input_view,
                    frame.width,
                    frame.height,
                    DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
                )
            }
            DecodedVideoFramePayload::Software { data, strides } => {
                let texture = self.ensure_software_texture(frame.width, frame.height)?;
                upload_i420_as_bgra(
                    &self.graphics,
                    &texture,
                    frame.width,
                    frame.height,
                    data,
                    *strides,
                )?;
                let input_view = self.create_input_view(&texture, 0)?;
                self.blit(
                    input_view,
                    frame.width,
                    frame.height,
                    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                )
            }
        }
    }

    fn render_enhanced_frame(
        &mut self,
        frame: &DecodedVideoFrame,
        target_width: u32,
        target_height: u32,
        quality: VideoEnhancementQuality,
    ) -> std::result::Result<(), EnhancementRenderError> {
        let (source_texture, source_array_index, input_color_space) = match &frame.payload {
            DecodedVideoFramePayload::D3D11(texture) => {
                if !Arc::ptr_eq(texture.graphics(), &self.graphics) {
                    return Err(RenderError::DeviceMismatch.into());
                }
                if texture.texture_format() != TextureFormat::NV12 {
                    return Err(RenderError::InvalidFrame.into());
                }

                (
                    texture.as_raw().clone(),
                    texture.array_index(),
                    DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
                )
            }
            DecodedVideoFramePayload::Software { data, strides } => {
                let texture = self.ensure_software_texture(frame.width, frame.height)?;
                upload_i420_as_bgra(
                    &self.graphics,
                    &texture,
                    frame.width,
                    frame.height,
                    data,
                    *strides,
                )?;

                (texture, 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709)
            }
        };

        let enhanced = self
            .video_enhancer
            .as_mut()
            .ok_or(RenderError::TextureUnavailable)?
            .evaluate(
                EnhancementSource {
                    texture: &source_texture,
                    array_index: source_array_index,
                    width: frame.width,
                    height: frame.height,
                    color_space: input_color_space,
                },
                (target_width, target_height),
                quality,
            )?;

        self.ensure_processor(enhanced.width, enhanced.height)?;
        self.ensure_output_view()?;
        let input_view = self.create_input_view(&enhanced.texture, 0)?;
        self.blit(
            input_view,
            enhanced.width,
            enhanced.height,
            DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
        )?;
        Ok(())
    }

    fn ensure_processor(&mut self, input_width: u32, input_height: u32) -> Result<()> {
        if self.processor.as_ref().is_some_and(|processor| {
            processor.input_width == input_width
                && processor.input_height == input_height
                && processor.output_width == self.width
                && processor.output_height == self.height
        }) {
            return Ok(());
        }

        self.output_view = None;
        let description = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: PROCESSOR_FRAME_RATE,
            InputWidth: input_width,
            InputHeight: input_height,
            OutputFrameRate: PROCESSOR_FRAME_RATE,
            OutputWidth: self.width,
            OutputHeight: self.height,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        let enumerator = unsafe {
            self.video_device
                .CreateVideoProcessorEnumerator(&description)?
        };
        let processor = unsafe { self.video_device.CreateVideoProcessor(&enumerator, 0)? };
        let background = D3D11_VIDEO_COLOR {
            Anonymous: D3D11_VIDEO_COLOR_0 {
                RGBA: D3D11_VIDEO_COLOR_RGBA {
                    R: 0.0,
                    G: 0.0,
                    B: 0.0,
                    A: 1.0,
                },
            },
        };
        unsafe {
            self.video_context.VideoProcessorSetOutputBackgroundColor(
                &processor,
                false,
                &background,
            );
        }
        unsafe {
            self.video_context1.VideoProcessorSetOutputColorSpace1(
                &processor,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );
        }
        self.processor = Some(VideoProcessorState {
            enumerator,
            processor,
            input_width,
            input_height,
            output_width: self.width,
            output_height: self.height,
        });

        Ok(())
    }

    fn ensure_output_view(&mut self) -> Result<()> {
        if self.output_view.is_some() {
            return Ok(());
        }

        let processor = self
            .processor
            .as_ref()
            .ok_or(RenderError::VideoProcessorUnavailable)?;
        let backbuffer: ID3D11Texture2D = unsafe { self.swap_chain.GetBuffer(0)? };
        let description = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut output_view = None;
        unsafe {
            self.video_device.CreateVideoProcessorOutputView(
                &backbuffer,
                &processor.enumerator,
                &description,
                Some(&mut output_view),
            )?;
        }
        self.output_view = Some(output_view.ok_or(RenderError::SurfaceUnavailable)?);

        Ok(())
    }

    fn create_input_view(
        &self,
        texture: &ID3D11Texture2D,
        array_index: u32,
    ) -> Result<ID3D11VideoProcessorInputView> {
        let processor = self
            .processor
            .as_ref()
            .ok_or(RenderError::VideoProcessorUnavailable)?;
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
        let mut input_view = None;
        unsafe {
            self.video_device.CreateVideoProcessorInputView(
                texture,
                &processor.enumerator,
                &description,
                Some(&mut input_view),
            )?;
        }

        input_view.ok_or(RenderError::SurfaceUnavailable)
    }

    fn blit(
        &self,
        input_view: ID3D11VideoProcessorInputView,
        input_width: u32,
        input_height: u32,
        input_color_space: windows::Win32::Graphics::Dxgi::Common::DXGI_COLOR_SPACE_TYPE,
    ) -> Result<()> {
        let processor = self
            .processor
            .as_ref()
            .ok_or(RenderError::VideoProcessorUnavailable)?;
        let output_view = self
            .output_view
            .as_ref()
            .ok_or(RenderError::SurfaceUnavailable)?;
        let source_rect = RECT {
            left: 0,
            top: 0,
            right: input_width as i32,
            bottom: input_height as i32,
        };
        let destination_rect = aspect_fit_rect(
            input_width,
            input_height,
            processor.output_width,
            processor.output_height,
        );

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
                Some(&source_rect),
            );
            self.video_context.VideoProcessorSetStreamDestRect(
                &processor.processor,
                0,
                true,
                Some(&destination_rect),
            );
        }
        unsafe {
            self.video_context1.VideoProcessorSetStreamColorSpace1(
                &processor.processor,
                0,
                input_color_space,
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
                output_view,
                0,
                std::slice::from_ref(&stream),
            )
        };
        let input_view = ManuallyDrop::into_inner(stream.pInputSurface);
        drop(input_view);

        result?;
        Ok(())
    }

    fn ensure_software_texture(&mut self, width: u32, height: u32) -> Result<ID3D11Texture2D> {
        let matches = self
            .software_texture
            .as_ref()
            .is_some_and(|texture| texture.width == width && texture.height == height);
        if !matches {
            let mut texture = None;
            unsafe {
                self.graphics.device().CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: width,
                        Height: height,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_DYNAMIC,
                        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                        MiscFlags: 0,
                    },
                    None,
                    Some(&mut texture),
                )?;
            }

            self.software_texture = Some(SoftwareTexture {
                texture: texture.ok_or(RenderError::TextureUnavailable)?,
                width,
                height,
            });
        }

        self.software_texture
            .as_ref()
            .map(|texture| texture.texture.clone())
            .ok_or(RenderError::TextureUnavailable)
    }

    fn clear_black(&self) -> Result<()> {
        let view = self
            .backbuffer_view
            .as_ref()
            .ok_or(RenderError::SurfaceUnavailable)?;
        unsafe {
            self.graphics
                .context()
                .ClearRenderTargetView(view, &[0.0, 0.0, 0.0, 1.0]);
        }

        Ok(())
    }
}

fn aspect_fit_rect(
    frame_width: u32,
    frame_height: u32,
    output_width: u32,
    output_height: u32,
) -> RECT {
    let (width, height) = aspect_fit_size(frame_width, frame_height, output_width, output_height);
    let left = (output_width - width) / 2;
    let top = (output_height - height) / 2;

    RECT {
        left: left as i32,
        top: top as i32,
        right: (left + width) as i32,
        bottom: (top + height) as i32,
    }
}

fn aspect_fit_size(
    frame_width: u32,
    frame_height: u32,
    output_width: u32,
    output_height: u32,
) -> (u32, u32) {
    let frame_aspect = frame_width as f64 / frame_height as f64;
    let output_aspect = output_width as f64 / output_height as f64;
    let (width, height) = if frame_aspect > output_aspect {
        (
            output_width,
            (output_width as f64 / frame_aspect).round().max(1.0) as u32,
        )
    } else {
        (
            (output_height as f64 * frame_aspect).round().max(1.0) as u32,
            output_height,
        )
    };
    let width = width.min(output_width);
    let height = height.min(output_height);
    (width, height)
}

fn upload_i420_as_bgra(
    graphics: &Graphics,
    texture: &ID3D11Texture2D,
    width: u32,
    height: u32,
    data: &[u8],
    strides: [u32; 3],
) -> Result<()> {
    let context = graphics.context();
    let width = width as usize;
    let height = height as usize;
    let chroma_width = width.div_ceil(2);
    let chroma_height = height.div_ceil(2);
    let y_stride = strides[0] as usize;
    let u_stride = strides[1] as usize;
    let v_stride = strides[2] as usize;
    if y_stride < width || u_stride < chroma_width || v_stride < chroma_width {
        return Err(RenderError::InvalidFrame);
    }

    let u_offset = y_stride
        .checked_mul(height)
        .ok_or(RenderError::InvalidFrame)?;
    let v_offset = u_offset
        .checked_add(
            u_stride
                .checked_mul(chroma_height)
                .ok_or(RenderError::InvalidFrame)?,
        )
        .ok_or(RenderError::InvalidFrame)?;
    let required = v_offset
        .checked_add(
            v_stride
                .checked_mul(chroma_height)
                .ok_or(RenderError::InvalidFrame)?,
        )
        .ok_or(RenderError::InvalidFrame)?;
    if required > data.len() {
        return Err(RenderError::InvalidFrame);
    }

    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    unsafe {
        context.Map(texture, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))?;
    }

    let result = (|| {
        let row_pitch = mapped.RowPitch as usize;
        if mapped.pData.is_null() || row_pitch < width.saturating_mul(4) {
            return Err(RenderError::InvalidFrame);
        }

        let destination = mapped.pData.cast::<u8>();
        for row in 0..height {
            for column in 0..width {
                let luma = data[row * y_stride + column] as f32;
                let chroma_index = (row / 2) * u_stride + column / 2;
                let cb = data[u_offset + chroma_index] as f32;
                let cr = data[v_offset + chroma_index] as f32;
                let luma = 1.164_383_5 * (luma - 16.0);
                let cb = cb - 128.0;
                let cr = cr - 128.0;
                let red = (luma + 1.792_741 * cr).clamp(0.0, 255.0).round() as u8;
                let green = (luma - 0.213_249 * cb - 0.532_909 * cr)
                    .clamp(0.0, 255.0)
                    .round() as u8;
                let blue = (luma + 2.112_402 * cb).clamp(0.0, 255.0).round() as u8;
                let pixel = unsafe { destination.add(row * row_pitch + column.saturating_mul(4)) };
                unsafe {
                    *pixel = blue;
                    *pixel.add(1) = green;
                    *pixel.add(2) = red;
                    *pixel.add(3) = u8::MAX;
                }
            }
        }

        Ok(())
    })();

    unsafe {
        context.Unmap(texture, 0);
    }

    result
}
