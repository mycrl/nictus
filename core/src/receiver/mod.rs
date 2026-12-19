//! Native WebRTC receiver, D3D11VA decoding, rendering, input, and statistics.

use std::sync::Arc;

use parking_lot::Mutex;
use thiserror::Error;
use winit::{
    dpi::PhysicalSize,
    event::{DeviceEvent, WindowEvent},
    keyboard::PhysicalKey,
    window::Window,
};

use crate::{
    codec::DecodedVideoFrame,
    graphics::Graphics,
    input::InputMessage,
    receiver::stats::ReceiverStats,
    session::{MediaSessionSignaling, MediaSessionState, SessionInfo, Signal},
};

mod audio;
mod decoder_adapter;
mod input;
pub mod render;
mod session;
pub mod stats;

use audio::AudioPlayback;
use input::ReceiverInput;

pub use audio::AudioPlaybackState;
pub use decoder_adapter::NictusVideoDecoderFactory;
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
/// The application owns the native window and its event loop. It forwards
/// winit window and device events through [`handle_window_event`](Self::handle_window_event)
/// and [`handle_device_event`](Self::handle_device_event). The core owns the
/// swap chain, color conversion, presentation, decoded audio playback, remote
/// input mapping, and host-cursor capture.
pub struct Receiver {
    renderer: ReceiverRenderer,
    session: ReceiverSession,
    latest_frame: Arc<Mutex<Option<DecodedVideoFrame>>>,
    input: Arc<ReceiverInput>,
    audio: Option<AudioPlayback>,
    audio_state: AudioPlaybackState,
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
        let input = Arc::new(ReceiverInput::new(
            Arc::clone(&window),
            session.input_sender(),
        ));
        let cursor_input = Arc::clone(&input);
        session.set_host_cursor_handler(move |state| {
            cursor_input.set_host_cursor_visible(state.is_visible());
        });
        let (audio, audio_state) = match AudioPlayback::new() {
            Ok(playback) => {
                let handle = playback.handle();
                session.set_audio_playback_handler(move |frame| handle.push(&frame));

                (Some(playback), AudioPlaybackState::Disabled)
            }
            Err(error) => {
                tracing::warn!(
                    target: "receiver.audio",
                    %error,
                    "receiver audio playback is unavailable"
                );

                (None, AudioPlaybackState::Unavailable)
            }
        };

        Ok(Self {
            renderer,
            session,
            latest_frame,
            input,
            audio,
            audio_state,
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

    /// Installs the application decoded PCM callback.
    ///
    /// Core audio playback remains enabled and independent of this callback.
    pub fn set_audio_handler<F>(&self, handler: F)
    where
        F: Fn(crate::codec::AudioFrame) + Send + Sync + 'static,
    {
        self.session.set_audio_handler(handler);
    }

    /// Installs the application host-cursor visibility callback.
    ///
    /// Core input capture continues tracking host cursor visibility regardless
    /// of this application callback.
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

    /// Forwards one winit window event to core rendering and input handling.
    ///
    /// The application creates and owns the native window and forwards
    /// [`WindowEvent`] values received by its event loop. Resize, redraw,
    /// focus, keyboard, pointer, button, and wheel handling are owned by the
    /// receiver.
    ///
    /// ```no_run
    /// use nictus_core::receiver::Receiver;
    /// use winit::event::WindowEvent;
    ///
    /// fn forward(receiver: &mut Receiver, event: &WindowEvent) {
    ///     receiver.handle_window_event(event);
    /// }
    /// ```
    pub fn handle_window_event(&mut self, event: &WindowEvent) {
        match event {
            WindowEvent::Resized(size) => {
                self.renderer.resize(*size);
                self.input.set_window_size(*size);
                self.renderer.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.render() {
                    tracing::warn!(
                        target: "render",
                        %error,
                        "failed to present decoded frame"
                    );
                }
            }
            WindowEvent::Focused(focused) => self.input.set_focused(*focused),
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } => {
                if !*is_synthetic && let PhysicalKey::Code(code) = event.physical_key {
                    self.input.handle_key(code, event.state, event.repeat);
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let frame_size = self
                    .latest_frame
                    .lock()
                    .as_ref()
                    .map(|frame| (frame.width, frame.height));
                self.input
                    .handle_cursor_moved(position.x, position.y, frame_size);
            }
            WindowEvent::MouseInput { state, button, .. } => {
                self.input.handle_mouse_input(*state, *button);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                self.input.handle_mouse_wheel(*delta);
            }
            WindowEvent::CloseRequested => self.input.shutdown(),
            _ => {}
        }
    }

    /// Forwards one winit device event to core remote input handling.
    ///
    /// Raw relative mouse motion is used when the host hides its pointer and
    /// remote control is enabled.
    pub fn handle_device_event(&mut self, event: &DeviceEvent) {
        if let DeviceEvent::MouseMotion { delta } = event {
            self.input.handle_mouse_motion(delta.0, delta.1);
        }
    }

    /// Enables or disables remote keyboard and mouse forwarding.
    ///
    /// Disabling control releases every held remote key and mouse button and
    /// restores the local window pointer.
    pub fn set_control_enabled(&mut self, enabled: bool) {
        self.input.set_control_enabled(enabled);
    }

    /// Returns whether remote keyboard and mouse forwarding is enabled.
    pub fn control_enabled(&self) -> bool {
        self.input.control_enabled()
    }

    /// Returns whether the remote host currently reports its pointer visible.
    pub fn host_cursor_visible(&self) -> bool {
        self.input.host_cursor_visible()
    }

    /// Enables or disables decoded audio playback.
    ///
    /// Audio must still be negotiated through
    /// [`ReceiverSessionConfig::audio_enabled`], but playback can be toggled
    /// without renegotiating the session. Returns the resulting playback state.
    pub fn set_audio_enabled(&mut self, enabled: bool) -> AudioPlaybackState {
        if let Some(audio) = &self.audio {
            audio.set_enabled(enabled);
            self.audio_state = if enabled {
                AudioPlaybackState::Active
            } else {
                AudioPlaybackState::Disabled
            };
        } else {
            self.audio_state = AudioPlaybackState::Unavailable;
        }

        self.audio_state
    }

    /// Returns the current decoded audio playback state.
    pub fn audio_playback_state(&self) -> AudioPlaybackState {
        self.audio_state
    }

    /// Releases remote input state and restores the local window pointer.
    ///
    /// Applications should call this when closing the video window or ending a
    /// session, while the winit event loop is still running. Dropping the
    /// receiver still releases held remote keys and buttons, but cannot safely
    /// call back into a window whose event loop has already stopped.
    pub fn shutdown(&mut self) {
        self.input.shutdown();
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
