//! High-level Nictus SDK.
//!
//! The crate provides a source-agnostic sender, a native receiver, Windows
//! capture, D3D11VA decoding, D3D11 presentation, input, and codecs.

pub mod codec;
pub mod convert;
pub mod graphics;
pub mod input;
pub mod receiver;
pub mod rtc;
pub mod sender;
pub mod session;

use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

use crate::{
    codec::{remove_log_handler, set_log_handler},
    graphics::{
        Graphics, GraphicsError,
        adapter::{AdapterLuid, AdapterSelection, AdapterSelector},
    },
    receiver::{
        Receiver, ReceiverResult, ReceiverSession, ReceiverSessionConfig, ReceiverSessionResult,
    },
    rtc::{InitializeError, initialize as initialize_streamer, shutdown as shutdown_streamer},
    sender::{
        capture::{CaptureError, initialize_runtime},
        desktop::{
            DesktopSender, DesktopSenderConfig, DesktopSenderResult, select_hardware_encoder,
        },
        session::{SenderSession, SenderSessionConfig, SenderSessionResult},
    },
    session::{MediaSessionSignaling, SessionInfo},
};

#[doc(hidden)]
pub mod cxx {
    //! Generated C ABI bindings grouped by their native subsystem.
    //!
    //! These modules are an implementation boundary for the Rust wrappers. They
    //! are public only because a few low-level streamer APIs expose native
    //! pointers.

    /// librtc and WebRTC bindings.
    #[doc(hidden)]
    pub mod streamer {
        #![allow(
            dead_code,
            missing_docs,
            unused_imports,
            non_snake_case,
            non_camel_case_types,
            non_upper_case_globals,
            rustdoc::broken_intra_doc_links,
            rustdoc::invalid_html_tags,
            rustdoc::private_intra_doc_links
        )]

        include!(concat!(env!("OUT_DIR"), "/streamer_bindings.rs"));
    }
}

const RUNTIME_UNINITIALIZED: u8 = 0;
const RUNTIME_ACTIVE: u8 = 1;
const RUNTIME_CLOSED: u8 = 2;

static RUNTIME_STATE: AtomicU8 = AtomicU8::new(RUNTIME_UNINITIALIZED);

/// Failure while creating the process-wide Nictus runtime.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RuntimeError {
    /// A runtime is already active in this process.
    #[error("a Nictus runtime is already active")]
    AlreadyActive,
    /// The one-shot runtime was already shut down.
    #[error("the Nictus runtime has already been shut down")]
    Closed,
    /// Windows Runtime initialization failed.
    #[error("capture runtime initialization failed: {0}")]
    Capture(#[from] CaptureError),
    /// WebRTC or ABI initialization failed.
    #[error(transparent)]
    Rtc(#[from] InitializeError),
}

/// Result type used while creating a [`Runtime`].
pub type RuntimeResult<T> = std::result::Result<T, RuntimeError>;

struct RuntimeInner;

impl Drop for RuntimeInner {
    fn drop(&mut self) {
        if RUNTIME_STATE.swap(RUNTIME_CLOSED, Ordering::AcqRel) == RUNTIME_ACTIVE {
            remove_log_handler();
            shutdown_streamer();

            tracing::info!(target: "nictus", "Nictus runtime shut down");
        }
    }
}

/// Owns the process-wide Nictus capture and WebRTC lifecycle.
///
/// Creating a runtime initializes WinRT, librtc, and log handlers. The runtime
/// can be created once per process. Dropping the final runtime owner shuts
/// those process-wide services down; [`Nictus`] values created from this
/// runtime keep it alive until they are dropped.
///
/// ```no_run
/// use nictus_core::Runtime;
///
/// let runtime = Runtime::new()?;
/// let nictus = runtime.create_nictus()?;
/// // Use `nictus` and create sessions before either value is dropped.
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[must_use = "dropping Runtime shuts down the process-wide Nictus runtime"]
pub struct Runtime {
    inner: Arc<RuntimeInner>,
}

impl Runtime {
    /// Initializes the process-wide Nictus runtime once.
    ///
    /// ```no_run
    /// use nictus_core::Runtime;
    ///
    /// let runtime = Runtime::new()?;
    /// # Ok::<(), nictus_core::RuntimeError>(())
    /// ```
    pub fn new() -> RuntimeResult<Self> {
        match RUNTIME_STATE.compare_exchange(
            RUNTIME_UNINITIALIZED,
            RUNTIME_ACTIVE,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => {}
            Err(RUNTIME_ACTIVE) => return Err(RuntimeError::AlreadyActive),
            Err(RUNTIME_CLOSED) | Err(_) => return Err(RuntimeError::Closed),
        }

        if let Err(error) = initialize_runtime() {
            RUNTIME_STATE.store(RUNTIME_CLOSED, Ordering::Release);
            tracing::error!(target: "nictus", %error, "capture runtime initialization failed");

            return Err(error.into());
        }

        if let Err(error) = initialize_streamer() {
            RUNTIME_STATE.store(RUNTIME_CLOSED, Ordering::Release);
            tracing::error!(target: "nictus", %error, "WebRTC runtime initialization failed");

            return Err(error.into());
        }

        set_log_handler();

        tracing::info!(target: "nictus", "Nictus runtime initialized");

        Ok(Self {
            inner: Arc::new(RuntimeInner),
        })
    }

    /// Creates one [`Nictus`] instance using automatic adapter selection.
    pub fn create_nictus(&self) -> NictusResult<Nictus> {
        self.create_nictus_with_adapter_selection(AdapterSelection::Auto)
    }

    /// Creates one [`Nictus`] instance using an explicit adapter policy.
    ///
    /// ```no_run
    /// use nictus_core::{Runtime, graphics::adapter::AdapterSelection};
    ///
    /// let runtime = Runtime::new()?;
    /// let nictus = runtime.create_nictus_with_adapter_selection(
    ///     AdapterSelection::Name("NVIDIA".to_owned()),
    /// )?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn create_nictus_with_adapter_selection(
        &self,
        selection: AdapterSelection,
    ) -> NictusResult<Nictus> {
        Ok(Nictus {
            graphics: Arc::new(AdapterSelector::create_graphics(selection)?),
            _runtime: Arc::clone(&self.inner),
        })
    }

    /// Creates one [`Nictus`] instance on a specific DXGI adapter.
    ///
    /// ```no_run
    /// use nictus_core::{Runtime, graphics::adapter::AdapterLuid};
    ///
    /// let runtime = Runtime::new()?;
    /// let adapter = AdapterLuid::new(0x1234_5678, 0x09ab_cdef);
    /// let nictus = runtime.create_nictus_for_adapter(adapter)?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn create_nictus_for_adapter(&self, adapter_luid: AdapterLuid) -> NictusResult<Nictus> {
        tracing::info!(
            target: "graphics",
            luid = ?adapter_luid,
            "creating Nictus graphics device on requested adapter"
        );

        Ok(Nictus {
            graphics: Arc::new(Graphics::new_for_adapter(adapter_luid)?),
            _runtime: Arc::clone(&self.inner),
        })
    }
}

/// Failure while constructing one [`Nictus`] SDK instance.
#[derive(Debug, thiserror::Error)]
pub enum NictusError {
    /// The shared D3D11 graphics device could not be created or used.
    #[error(transparent)]
    Graphics(#[from] GraphicsError),
}

/// Result type used while constructing a [`Nictus`] instance.
pub type NictusResult<T> = std::result::Result<T, NictusError>;

/// One Nictus SDK instance shared by sender and receiver APIs.
pub struct Nictus {
    graphics: Arc<Graphics>,
    _runtime: Arc<RuntimeInner>,
}

impl Nictus {
    /// Returns the graphics device shared by this instance.
    ///
    /// ```no_run
    /// use std::sync::Arc;
    ///
    /// use nictus_core::{Nictus, graphics::Graphics};
    ///
    /// fn use_graphics(graphics: &Arc<Graphics>) {
    ///     let _device = graphics.device();
    /// }
    ///
    /// # fn run(nictus: &Nictus) {
    /// use_graphics(nictus.graphics());
    /// # }
    /// ```
    pub fn graphics(&self) -> &Arc<Graphics> {
        &self.graphics
    }

    /// Creates one source-agnostic sender session.
    ///
    /// Callers submit frames through the returned session's
    /// [`sender::SenderMediaHandle`].
    ///
    /// ```no_run
    /// use nictus_core::{
    ///     Nictus,
    ///     codec::VideoCodecId as VideoCodec,
    ///     rtc::VideoResolution,
    ///     sender::{SenderSessionConfig, SenderSessionError},
    ///     session::{IceServer, NoopMediaSessionSignaling, SessionInfo, VideoSettings},
    /// };
    ///
    /// async fn run(nictus: &Nictus) -> Result<(), SenderSessionError> {
    ///     let info = SessionInfo {
    ///         id: "custom-source".to_owned(),
    ///         settings: VideoSettings {
    ///             codec: VideoCodec::AVC,
    ///             resolution: VideoResolution {
    ///                 width: 1280,
    ///                 height: 720,
    ///             },
    ///             fps: 60,
    ///             bitrate_kbps: 8_000,
    ///         },
    ///         ice_servers: vec![IceServer {
    ///             urls: vec!["stun:stun.example.com:3478".to_owned()],
    ///             ..Default::default()
    ///         }],
    ///     };
    ///     let mut session = nictus
    ///         .create_sender_session(
    ///             SenderSessionConfig::new(),
    ///             info,
    ///             NoopMediaSessionSignaling,
    ///         )
    ///         .await?;
    ///     session.start().await?;
    ///     Ok(())
    /// }
    /// ```
    pub async fn create_sender_session<H>(
        &self,
        config: SenderSessionConfig,
        session: SessionInfo,
        signaling: H,
    ) -> SenderSessionResult<SenderSession>
    where
        H: MediaSessionSignaling + 'static,
    {
        SenderSession::new(config, session, signaling, Arc::clone(&self.graphics)).await
    }

    /// Creates one desktop capture-backed sender.
    ///
    /// Creates the core media session and then attaches desktop capture,
    /// system-audio loopback, and optional browser input.
    ///
    /// ```no_run
    /// use nictus_core::{
    ///     Nictus,
    ///     codec::VideoCodecId as VideoCodec,
    ///     rtc::VideoResolution,
    ///     sender::{
    ///         SenderSessionConfig,
    ///         capture::video::MonitorInfo,
    ///         desktop::{DesktopSenderConfig, DesktopSenderError},
    ///     },
    ///     session::{NoopMediaSessionSignaling, SessionInfo, VideoSettings},
    /// };
    ///
    /// async fn run(nictus: &Nictus, monitor: MonitorInfo) -> Result<(), DesktopSenderError> {
    ///     let mut desktop = DesktopSenderConfig::new(monitor);
    ///     desktop.input_enabled = true;
    ///
    ///     let info = SessionInfo {
    ///         id: "desktop-session".to_owned(),
    ///         settings: VideoSettings {
    ///             codec: VideoCodec::AVC,
    ///             resolution: VideoResolution {
    ///                 width: 1920,
    ///                 height: 1080,
    ///             },
    ///             fps: 60,
    ///             bitrate_kbps: 12_000,
    ///         },
    ///         ice_servers: Vec::new(),
    ///     };
    ///     let mut session = nictus
    ///         .create_desktop_sender(
    ///             SenderSessionConfig::new(),
    ///             info,
    ///             NoopMediaSessionSignaling,
    ///             desktop,
    ///         )
    ///         .await?;
    ///     session.start().await?;
    ///     Ok(())
    /// }
    /// ```
    pub async fn create_desktop_sender<H>(
        &self,
        mut config: SenderSessionConfig,
        session: SessionInfo,
        signaling: H,
        desktop: DesktopSenderConfig,
    ) -> DesktopSenderResult<DesktopSender>
    where
        H: MediaSessionSignaling + 'static,
    {
        select_hardware_encoder(&mut config, session.settings.codec, &self.graphics)?;
        config.audio_enabled = desktop.audio.is_some();

        let media =
            SenderSession::new(config, session, signaling, Arc::clone(&self.graphics)).await?;

        DesktopSender::attach(media, desktop, Arc::clone(&self.graphics))
    }

    /// Creates a headless native receiver session with core-owned D3D11VA
    /// decoding.
    ///
    /// ```no_run
    /// use nictus_core::{
    ///     Nictus,
    ///     receiver::{ReceiverSessionConfig, ReceiverSessionError},
    ///     session::{NoopMediaSessionSignaling, SessionInfo},
    /// };
    ///
    /// async fn open(
    ///     nictus: &Nictus,
    ///     session: SessionInfo,
    /// ) -> Result<(), ReceiverSessionError> {
    ///     let mut receiver = nictus
    ///         .create_receiver_session(
    ///             ReceiverSessionConfig::new(),
    ///             session,
    ///             NoopMediaSessionSignaling,
    ///         )
    ///         .await?;
    ///     receiver.start().await?;
    ///     Ok(())
    /// }
    /// ```
    pub async fn create_receiver_session<H>(
        &self,
        config: ReceiverSessionConfig,
        session: SessionInfo,
        signaling: H,
    ) -> ReceiverSessionResult<ReceiverSession>
    where
        H: MediaSessionSignaling + 'static,
    {
        ReceiverSession::new(config, session, signaling, Arc::clone(&self.graphics)).await
    }

    /// Creates a native receiver with core-owned D3D11VA decoding and D3D11
    /// rendering.
    ///
    /// The returned [`Receiver`] exposes signaling and input methods while
    /// owning the renderer. The application's window event loop forwards
    /// resize and redraw events to it.
    ///
    /// ```no_run
    /// use std::sync::Arc;
    ///
    /// use nictus_core::{
    ///     Nictus,
    ///     receiver::ReceiverSessionConfig,
    ///     session::{NoopMediaSessionSignaling, SessionInfo},
    /// };
    /// use winit::window::Window;
    ///
    /// async fn open(
    ///     nictus: &Nictus,
    ///     window: Arc<Window>,
    ///     session: SessionInfo,
    /// ) -> Result<(), nictus_core::receiver::ReceiverError> {
    ///     let mut receiver = nictus
    ///         .create_receiver(
    ///             ReceiverSessionConfig::new(),
    ///             session,
    ///             NoopMediaSessionSignaling,
    ///             window,
    ///         )
    ///         .await?;
    ///     receiver.start().await?;
    ///     Ok(())
    /// }
    /// ```
    pub async fn create_receiver<H>(
        &self,
        config: ReceiverSessionConfig,
        session: SessionInfo,
        signaling: H,
        window: Arc<winit::window::Window>,
    ) -> ReceiverResult<Receiver>
    where
        H: MediaSessionSignaling + 'static,
    {
        Receiver::new(
            config,
            session,
            signaling,
            Arc::clone(&self.graphics),
            window,
        )
        .await
    }
}
