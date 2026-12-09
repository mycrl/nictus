//! High-level Nictus SDK.
//!
//! The crate provides Windows capture, WebRTC media sessions, browser input,
//! and the associated codec stack.

pub mod codec;
pub mod desktop;
pub mod session;

pub use capture;
pub use hal;
pub use input;
pub use streamer;

use std::sync::{
    Arc, LazyLock,
    atomic::{AtomicBool, Ordering},
};

use capture::initialize_runtime;
use codec::{remove_log_handler, set_log_handler};
use desktop::{
    DesktopMediaSession, DesktopMediaSessionConfig, Result as DesktopResult,
    select_hardware_encoder,
};

use hal::Graphics;
use session::{
    MediaSession, MediaSessionConfig, MediaSessionError, MediaSessionSignaling,
    Result as MediaSessionResult, create_media_session,
};

use streamer::{initialize as initialize_streamer, shutdown as shutdown_streamer};

pub use session::{
    IceCandidate, IceServer, SessionDescription, SessionDescriptionType, SessionInfo, Signal,
    VideoCodec, VideoResolution, VideoSettings,
};

static INITIALIZED: LazyLock<AtomicBool> = LazyLock::new(|| AtomicBool::new(false));

/// Initializes process-wide capture, WebRTC, and log handling.
///
/// Repeated calls are safe. The function returns whether initialization was
/// attempted successfully by the underlying runtime setup.
///
/// ```no_run
/// use nictus_core::{Nictus, initialize, shutdown};
///
/// assert!(initialize());
/// let nictus = Nictus::new()?;
/// drop(nictus);
/// shutdown();
/// # Ok::<(), nictus_core::session::MediaSessionError>(())
/// ```
pub fn initialize() -> bool {
    if INITIALIZED.load(Ordering::Acquire) {
        return true;
    }

    if let Err(error) = initialize_runtime() {
        tracing::error!(target: "nictus", "{error}");

        return false;
    }

    if let Err(error) = initialize_streamer() {
        tracing::error!(target: "nictus", "{error:?}");

        return false;
    }

    set_log_handler();
    INITIALIZED.store(true, Ordering::Release);

    true
}

/// Releases process-wide SDK hooks.
///
/// All [`MediaSession`] values must be dropped before calling this function.
///
/// ```no_run
/// use nictus_core::{Nictus, initialize, shutdown};
///
/// initialize();
/// let nictus = Nictus::new()?;
/// // Create and use media sessions here.
/// drop(nictus);
/// shutdown();
/// # Ok::<(), nictus_core::session::MediaSessionError>(())
/// ```
pub fn shutdown() {
    if INITIALIZED.swap(false, Ordering::AcqRel) {
        remove_log_handler();
        shutdown_streamer();
    }
}

pub(crate) fn check_initialized() -> MediaSessionResult<()> {
    if INITIALIZED.load(Ordering::Acquire) {
        Ok(())
    } else {
        Err(MediaSessionError::NotInitialized)
    }
}

/// One Nictus SDK instance and its shared D3D11 graphics device.
pub struct Nictus {
    graphics: Arc<Graphics>,
}

impl Nictus {
    /// Creates the SDK graphics device.
    ///
    /// Call [`initialize`] before creating the instance. The returned value can
    /// be shared by multiple concurrent media sessions, but each process should
    /// normally create one instance.
    ///
    /// ```no_run
    /// use nictus_core::{Nictus, initialize, shutdown};
    ///
    /// initialize();
    /// let nictus = Nictus::new()?;
    /// let graphics = nictus.graphics();
    /// // Use `graphics` while creating codecs and media sessions.
    /// drop(nictus);
    /// shutdown();
    /// # Ok::<(), nictus_core::session::MediaSessionError>(())
    /// ```
    pub fn new() -> MediaSessionResult<Self> {
        check_initialized()?;

        Ok(Self {
            graphics: Arc::new(Graphics::new()?),
        })
    }

    /// Returns the graphics device shared by this instance.
    ///
    /// ```no_run
    /// use std::sync::Arc;
    ///
    /// use nictus_core::{Nictus, hal::Graphics};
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

    /// Creates one source-agnostic media session.
    ///
    /// This forwards to [`create_media_session`], which owns the
    /// implementation. Callers submit frames through the returned session's
    /// `MediaSessionMedia` handle.
    ///
    /// ```no_run
    /// use nictus_core::{
    ///     session::{MediaSessionConfig, MediaSessionError, NoopMediaSessionSignaling},
    ///     IceServer, Nictus, SessionInfo, VideoCodec, VideoResolution, VideoSettings,
    /// };
    ///
    /// async fn run(nictus: &Nictus) -> Result<(), MediaSessionError> {
    ///     let info = SessionInfo {
    ///         id: "custom-source".to_owned(),
    ///         settings: VideoSettings {
    ///             codec: VideoCodec::H264,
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
    ///         .create_media_session(MediaSessionConfig::new(), info, NoopMediaSessionSignaling)
    ///         .await?;
    ///     session.start().await?;
    ///     Ok(())
    /// }
    /// ```
    pub async fn create_media_session<H>(
        &self,
        config: MediaSessionConfig,
        session: SessionInfo,
        signaling: H,
    ) -> MediaSessionResult<MediaSession>
    where
        H: MediaSessionSignaling + 'static,
    {
        check_initialized()?;

        create_media_session(config, session, signaling, self.graphics.clone()).await
    }

    /// Creates one desktop capture-backed media session.
    ///
    /// Creates the core media session and then attaches desktop capture,
    /// system-audio loopback, and optional browser input.
    ///
    /// ```no_run
    /// use nictus_core::{
    ///     capture::MonitorInfo,
    ///     desktop::{DesktopMediaSessionConfig, DesktopMediaSessionError},
    ///     session::{MediaSessionConfig, NoopMediaSessionSignaling},
    ///     Nictus, SessionInfo, VideoCodec, VideoResolution, VideoSettings,
    /// };
    ///
    /// async fn run(
    ///     nictus: &Nictus,
    ///     monitor: MonitorInfo,
    /// ) -> Result<(), DesktopMediaSessionError> {
    ///     let mut desktop = DesktopMediaSessionConfig::new(monitor);
    ///     desktop.input_enabled = true;
    ///
    ///     let info = SessionInfo {
    ///         id: "desktop-session".to_owned(),
    ///         settings: VideoSettings {
    ///             codec: VideoCodec::H264,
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
    ///         .create_desktop_media_session(
    ///             MediaSessionConfig::new(),
    ///             desktop,
    ///             info,
    ///             NoopMediaSessionSignaling,
    ///         )
    ///         .await?;
    ///     session.start().await?;
    ///     Ok(())
    /// }
    /// ```
    pub async fn create_desktop_media_session<H>(
        &self,
        mut config: MediaSessionConfig,
        desktop: DesktopMediaSessionConfig,
        session: SessionInfo,
        signaling: H,
    ) -> DesktopResult<DesktopMediaSession>
    where
        H: MediaSessionSignaling + 'static,
    {
        check_initialized()?;

        select_hardware_encoder(&mut config, session.settings.codec.into(), &self.graphics)?;
        config.audio_enabled = desktop.audio.is_some();

        let media = create_media_session(config, session, signaling, self.graphics.clone()).await?;

        DesktopMediaSession::attach(media, desktop, self.graphics.clone())
    }
}
