//! Native WebRTC receiver, D3D11VA decoding, rendering, input, and statistics.

use std::sync::Arc;

use parking_lot::Mutex;
use thiserror::Error;
use winit::{dpi::PhysicalSize, window::Window};

use crate::{
    codec::DecodedVideoFrame,
    graphics::Graphics,
    input::InputMessage,
    receiver::stats::ReceiverStats,
    session::{MediaSessionSignaling, MediaSessionState, SessionInfo, Signal},
};

mod decoder_adapter;
pub mod render;
mod session;
pub mod stats;

pub(crate) use decoder_adapter::NictusVideoDecoderFactory;
pub use render::{
    ReceiverRenderer, RenderError, VideoEnhancementConfig, VideoEnhancementQuality,
    VideoEnhancementState,
};
pub use session::{
    ReceiverSession, ReceiverSessionConfig, ReceiverSessionError, ReceiverSessionResult,
};

/// Failure while running the core-rendered receiver.
#[derive(Debug, Error)]
pub enum ReceiverError {
    /// The underlying WebRTC receiver session failed.
    #[error(transparent)]
    Session(#[from] ReceiverSessionError),
    /// The core D3D11 renderer failed.
    #[error(transparent)]
    Render(#[from] RenderError),
}

/// Result type used by the core-rendered receiver.
pub type ReceiverResult<T> = std::result::Result<T, ReceiverError>;

/// One receiver with core-owned D3D11VA decoding and D3D11 rendering.
///
/// The application owns the window event loop. It forwards resize and redraw
/// events to [`resize`](Self::resize) and [`render`](Self::render), while the
/// core owns the swap chain, color conversion, and presentation.
pub struct Receiver {
    renderer: ReceiverRenderer,
    session: ReceiverSession,
    latest_frame: Arc<Mutex<Option<DecodedVideoFrame>>>,
}

impl Receiver {
    /// Creates a receiver and renderer sharing one D3D11 device.
    pub async fn new<H>(
        config: ReceiverSessionConfig,
        session: SessionInfo,
        signaling: H,
        graphics: Arc<Graphics>,
        window: Arc<Window>,
    ) -> ReceiverResult<Self>
    where
        H: MediaSessionSignaling + 'static,
    {
        let renderer = ReceiverRenderer::new(Arc::clone(&window), Arc::clone(&graphics))?;
        let latest_frame = Arc::new(Mutex::new(None));
        let frame_slot = Arc::clone(&latest_frame);
        let redraw_window = Arc::clone(&window);
        let session = ReceiverSession::new(config, session, signaling, graphics).await?;
        session.add_video_handler(move |frame| {
            *frame_slot.lock() = Some(frame);
            redraw_window.request_redraw();
        });

        Ok(Self {
            renderer,
            session,
            latest_frame,
        })
    }

    /// Returns the immutable session metadata.
    pub fn session(&self) -> &SessionInfo {
        self.session.session()
    }

    /// Returns the current connection state.
    pub fn state(&self) -> MediaSessionState {
        self.session.state()
    }

    /// Returns the window that owns the rendering surface.
    pub fn window(&self) -> &Arc<Window> {
        self.renderer.window()
    }

    /// Installs an additional decoded-video callback in addition to core rendering.
    pub fn add_video_handler<F>(&self, handler: F)
    where
        F: Fn(DecodedVideoFrame) + Send + Sync + 'static,
    {
        self.session.add_video_handler(handler);
    }

    /// Installs the decoded PCM callback.
    pub fn set_audio_handler<F>(&self, handler: F)
    where
        F: Fn(crate::codec::AudioFrame) + Send + Sync + 'static,
    {
        self.session.set_audio_handler(handler);
    }

    /// Installs the host-cursor visibility callback.
    pub fn set_cursor_handler<F>(&self, handler: F)
    where
        F: Fn(crate::input::HostCursorState) + Send + Sync + 'static,
    {
        self.session.set_cursor_handler(handler);
    }

    /// Starts WebRTC offer generation.
    pub async fn start(&mut self) -> ReceiverResult<()> {
        self.session.start().await?;
        Ok(())
    }

    /// Applies one remote answer or ICE candidate.
    pub async fn on_signal(&mut self, signal: Signal) -> ReceiverResult<()> {
        self.session.on_signal(signal).await?;
        Ok(())
    }

    /// Sends one keyboard or mouse message to the remote agent.
    pub fn send_input(&self, message: &InputMessage) -> bool {
        self.session.send_input(message)
    }

    /// Reads normalized WebRTC receiver statistics.
    pub async fn stats(&self) -> ReceiverResult<ReceiverStats> {
        Ok(self.session.stats().await?)
    }

    /// Updates the swap chain after a window resize.
    pub fn resize(&mut self, size: PhysicalSize<u32>) {
        self.renderer.resize(size);
    }

    /// Presents the latest decoded frame, preserving its aspect ratio.
    pub fn render(&mut self) -> ReceiverResult<()> {
        let frame = self.latest_frame.lock().clone();
        self.renderer.render(frame.as_ref())?;
        Ok(())
    }

    /// Requests the window to schedule a redraw.
    pub fn request_redraw(&self) {
        self.renderer.request_redraw();
    }

    /// Enables, disables, or updates NVIDIA RTX Video Super Resolution.
    ///
    /// Enhancement is optional and disabled by default. Enabling it does not
    /// alter the decoder or WebRTC session; disabling it resumes the normal
    /// D3D11 presentation path.
    pub fn set_video_enhancement(
        &mut self,
        config: VideoEnhancementConfig,
    ) -> VideoEnhancementState {
        self.renderer.set_video_enhancement(config)
    }

    /// Returns the current NVIDIA RTX Video enhancement state.
    pub fn video_enhancement_state(&self) -> VideoEnhancementState {
        self.renderer.video_enhancement_state()
    }
}
