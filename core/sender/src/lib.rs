//! High-level Nictus SDK.
//!
//! The crate provides Windows capture, WebRTC media sessions, browser input,
//! and the associated codec stack.

mod ffi;

pub mod capture;
pub mod codec;
pub mod convert;
pub mod graphics;
pub mod input;
pub mod media;
pub mod rtc;
pub mod session;

use std::{
    str::FromStr,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering},
    },
};

use crate::{
    codec::{VideoCodec, VideoCodecId},
    graphics::{AdapterInfo, AdapterLuid, Graphics, GraphicsError},
    session::{
        MediaSession, MediaSessionConfig, MediaSessionError, MediaSessionSignaling,
        Result as MediaSessionResult,
        capture::{CaptureMediaSession, CaptureMediaSessionConfig, Result as CaptureResult},
        create_media_session,
        encoder::VideoCodecCatalog,
    },
};

#[doc(hidden)]
pub mod cxx {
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

    include!(concat!(env!("OUT_DIR"), "/bindings.rs"));
}

static INITIALIZED: LazyLock<AtomicBool> = LazyLock::new(|| AtomicBool::new(false));

/// Initializes process-wide capture, WebRTC, and log handling.
///
/// Repeated calls are safe. Returns `true` when this call or an earlier call
/// completed runtime setup, and `false` when capture or WebRTC initialization
/// failed.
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

    codec::set_log_handler();

    if let Err(error) = capture::initialize() {
        tracing::error!(target: "nictus", "{error}");

        return false;
    }

    if let Err(error) = rtc::initialize() {
        tracing::error!(target: "nictus", "{error:?}");

        return false;
    }

    INITIALIZED.store(true, Ordering::Release);

    tracing::info!(target: "nictus", "Nictus Core initialized");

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
        codec::remove_log_handler();
        rtc::shutdown();

        tracing::info!(target: "nictus", "Nictus Core shut down");
    }
}

pub(crate) fn check_initialized() -> MediaSessionResult<()> {
    if INITIALIZED.load(Ordering::Acquire) {
        Ok(())
    } else {
        Err(MediaSessionError::NotInitialized)
    }
}

/// Policy used by [`Nictus::new`] to place the shared D3D11 device.
///
/// Automatic selection probes hardware adapters and prefers the one with the
/// highest weighted encoder score, with NVENC ranked above QSV. The selected
/// device is fixed for the lifetime of the [`Nictus`] instance.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub enum AdapterSelection {
    /// Probe hardware adapters and prefer the best available video encoder.
    #[default]
    Auto,
    /// Let Windows and D3D11 choose the default hardware device.
    SystemDefault,
    /// Select the best matching adapter whose description contains this text.
    ///
    /// Matching is case-insensitive. For example, `NVIDIA` and `Intel` select
    /// adapters from those vendors without requiring a LUID.
    Name(String),
}

impl FromStr for AdapterSelection {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Ok(match value.trim().to_ascii_lowercase().as_str() {
            "auto" => AdapterSelection::Auto,
            "default" | "system-default" => AdapterSelection::SystemDefault,
            _ => AdapterSelection::Name(value.to_owned()),
        })
    }
}

/// One Nictus SDK instance and its shared D3D11 graphics device.
pub struct Nictus {
    graphics: Arc<Graphics>,
}

impl Nictus {
    /// Creates the SDK graphics device.
    ///
    /// Core probes hardware adapters and chooses the highest-scoring usable
    /// hardware video encoder set, ranking NVENC above QSV. The selected adapter
    /// remains fixed for this instance.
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
        Self::new_with_adapter_selection(AdapterSelection::Auto)
    }

    /// Creates the SDK using an explicit adapter selection policy.
    ///
    /// Automatic selection never requires a raw adapter LUID. Applications
    /// that need a human-readable override can use
    /// [`AdapterSelection::Name`], while [`Nictus::new_for_adapter`] remains
    /// available for engine integrations that already know the exact LUID.
    ///
    /// ```no_run
    /// use nictus_core::{AdapterSelection, Nictus};
    ///
    /// let nictus = Nictus::new_with_adapter_selection(AdapterSelection::Name("NVIDIA".to_owned()))?;
    /// # Ok::<(), nictus_core::session::MediaSessionError>(())
    /// ```
    pub fn new_with_adapter_selection(selection: AdapterSelection) -> MediaSessionResult<Self> {
        check_initialized()?;

        tracing::info!(
            target: "graphics",
            selection = ?selection,
            "creating Nictus graphics device"
        );

        Ok(Self {
            graphics: Self::create_graphics(selection)?,
        })
    }

    /// Creates the SDK on a specific DXGI adapter.
    ///
    /// Use this constructor when an engine owns the render device. Shared
    /// textures can only be opened when the Nictus D3D11 device is created on
    /// the same adapter as the engine resource.
    ///
    /// ```no_run
    /// use nictus_core::{Nictus, graphics::AdapterLuid};
    ///
    /// let adapter = AdapterLuid::new(0x1234_5678, 0x09ab_cdef);
    /// let nictus = Nictus::new_for_adapter(adapter)?;
    /// # Ok::<(), nictus_core::session::MediaSessionError>(())
    /// ```
    pub fn new_for_adapter(adapter_luid: AdapterLuid) -> MediaSessionResult<Self> {
        check_initialized()?;

        tracing::info!(
            target: "graphics",
            luid = ?adapter_luid,
            "creating Nictus graphics device on requested adapter"
        );

        Ok(Self {
            graphics: Arc::new(Graphics::new_for_adapter(adapter_luid)?),
        })
    }

    fn create_graphics(selection: AdapterSelection) -> MediaSessionResult<Arc<Graphics>> {
        match selection {
            AdapterSelection::SystemDefault => {
                tracing::info!(
                    target: "graphics",
                    selection = "system-default",
                    "using the Windows default D3D11 adapter"
                );

                Ok(Arc::new(Graphics::new()?))
            }
            AdapterSelection::Name(name) => Self::select_adapter(Some(&name))?
                .map(|(_, graphics)| graphics)
                .ok_or_else(|| GraphicsError::AdapterNameNotFound(name).into()),
            AdapterSelection::Auto => {
                if let Some((_, graphics)) = Self::select_adapter(None)? {
                    return Ok(graphics);
                }

                tracing::warn!(
                    target: "graphics",
                    "no adapter exposed a hardware video encoder; using the Windows default D3D11 adapter"
                );

                Ok(Arc::new(Graphics::new()?))
            }
        }
    }

    fn select_adapter(
        name: Option<&str>,
    ) -> MediaSessionResult<Option<(AdapterInfo, Arc<Graphics>)>> {
        let wanted = name.map(|name| name.trim().to_lowercase());
        let mut best = None;
        let mut last_error = None;
        let mut matched_adapters = 0;
        let mut probed_adapters = 0;

        for adapter in Graphics::available_adapters()? {
            if adapter.software {
                continue;
            }

            if let Some(wanted) = &wanted
                && !adapter.name.to_lowercase().contains(wanted)
            {
                continue;
            }

            matched_adapters += 1;

            let graphics = match Graphics::new_for_adapter(adapter.luid) {
                Ok(graphics) => Arc::new(graphics),
                Err(error) => {
                    last_error = Some(error);
                    continue;
                }
            };

            probed_adapters += 1;

            let implementations = [VideoCodecId::AVC, VideoCodecId::HEVC, VideoCodecId::AV1]
                .into_iter()
                .flat_map(|codec| VideoCodecCatalog::encoder_implementations(codec, &graphics))
                .collect::<Vec<_>>();

            let score = Self::encoder_score(&implementations);

            tracing::info!(
                target: "graphics",
                adapter = %adapter.name,
                luid = ?adapter.luid,
                score,
                encoder_count = implementations.len(),
                encoders = ?implementations,
                "probed video-encoder adapter"
            );

            if best
                .as_ref()
                .is_none_or(|(best_score, _, _)| score > *best_score)
            {
                best = Some((score, adapter, graphics));
            }
        }

        let Some((score, adapter, graphics)) = best else {
            if wanted.is_some() {
                tracing::warn!(
                    target: "graphics",
                    requested = name.unwrap_or_default(),
                    matched_adapters,
                    probed_adapters,
                    "no adapter matched the configured name or could be opened"
                );

                return Err(last_error
                    .unwrap_or_else(|| {
                        GraphicsError::AdapterNameNotFound(name.unwrap_or_default().to_owned())
                    })
                    .into());
            }

            tracing::warn!(
                target: "graphics",
                matched_adapters,
                probed_adapters,
                "no hardware adapter was available for video-encoder probing"
            );

            return Ok(None);
        };

        if wanted.is_none() && score == 0 {
            tracing::warn!(
                target: "graphics",
                matched_adapters,
                probed_adapters,
                "hardware adapters were found, but none exposed a usable hardware video encoder"
            );

            return Ok(None);
        }

        tracing::info!(
            target: "graphics",
            requested = name.unwrap_or("auto"),
            matched_adapters,
            probed_adapters,
            adapter = %adapter.name,
            luid = ?adapter.luid,
            score,
            "selected shared D3D11 adapter"
        );

        Ok(Some((adapter, graphics)))
    }

    fn encoder_score(implementations: &[VideoCodec]) -> u32 {
        implementations
            .iter()
            .map(|implementation| match implementation {
                VideoCodec::Nvidia(_) => 100,
                VideoCodec::Qsv(_) => 80,
                VideoCodec::Fallback => 0,
            })
            .sum()
    }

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

    /// Creates one source-agnostic media session.
    ///
    /// Use this when the application produces video or audio frames itself.
    /// Callers submit frames through the returned session's
    /// [`session::MediaPublisher`] handle.
    ///
    /// ```no_run
    /// use nictus_core::{
    ///     codec::VideoCodecId,
    ///     Nictus,
    ///     session::{
    ///         IceServer, MediaSessionConfig, MediaSessionError, MediaSessionSignaling, Signal,
    ///         VideoResolution, VideoStreamConfig,
    ///     },
    /// };
    ///
    /// struct Signaling;
    ///
    /// #[async_trait::async_trait]
    /// impl MediaSessionSignaling for Signaling {
    ///     fn on_signal(&self, _signal: Signal) {}
    ///
    ///     async fn recv_signal(&self) -> Option<Signal> {
    ///         std::future::pending().await
    ///     }
    /// }
    ///
    /// async fn run(nictus: &Nictus) -> Result<(), MediaSessionError> {
    ///     let mut config = MediaSessionConfig::new(
    ///         "custom-source",
    ///         VideoStreamConfig {
    ///             codec: VideoCodecId::AVC,
    ///             resolution: VideoResolution {
    ///                 width: 1280,
    ///                 height: 720,
    ///             },
    ///             fps: 60,
    ///             min_bitrate_kbps: 1_000,
    ///             bitrate_kbps: 8_000,
    ///             max_bitrate_kbps: 12_000,
    ///         },
    ///     );
    ///     config.ice_servers = vec![IceServer {
    ///         urls: vec!["stun:stun.example.com:3478".to_owned()],
    ///         ..Default::default()
    ///     }];
    ///     config.active_offer = true;
    ///     let session = nictus
    ///         .create_media_session(config, Signaling)
    ///         .await?;
    ///     Ok(())
    /// }
    /// ```
    pub async fn create_media_session<H>(
        &self,
        config: MediaSessionConfig,
        signaling: H,
    ) -> MediaSessionResult<MediaSession>
    where
        H: MediaSessionSignaling + 'static,
    {
        check_initialized()?;

        create_media_session(config, signaling, self.graphics.clone()).await
    }

    /// Creates one WGC capture-backed media session for a monitor or window.
    ///
    /// [`CaptureMediaSessionConfig::target`] selects the monitor or window.
    /// Core creates the underlying session and then attaches WGC video,
    /// system-audio loopback, and optional browser input. The returned session's
    /// audio track is enabled exactly when `capture.audio` is configured; the
    /// incoming `config.audio_enabled` value is replaced.
    ///
    /// ```no_run
    /// use nictus_core::{
    ///     codec::VideoCodecId,
    ///     capture::video::{CaptureInfo, MonitorInfo},
    ///     session::capture::{CaptureMediaSessionConfig, CaptureMediaSessionError},
    ///     Nictus,
    ///     session::{
    ///         MediaSessionConfig, MediaSessionSignaling, Signal, VideoResolution,
    ///         VideoStreamConfig,
    ///     },
    /// };
    ///
    /// struct Signaling;
    ///
    /// #[async_trait::async_trait]
    /// impl MediaSessionSignaling for Signaling {
    ///     fn on_signal(&self, _signal: Signal) {}
    ///
    ///     async fn recv_signal(&self) -> Option<Signal> {
    ///         std::future::pending().await
    ///     }
    /// }
    ///
    /// async fn run(
    ///     nictus: &Nictus,
    ///     monitor: MonitorInfo,
    /// ) -> Result<(), CaptureMediaSessionError> {
    ///     let mut capture =
    ///         CaptureMediaSessionConfig::new(CaptureInfo::Monitor(monitor));
    ///     capture.input_enabled = true;
    ///
    ///     let config = MediaSessionConfig::new(
    ///         "capture-session",
    ///         VideoStreamConfig {
    ///             codec: VideoCodecId::AVC,
    ///             resolution: VideoResolution {
    ///                 width: 1920,
    ///                 height: 1080,
    ///             },
    ///             fps: 60,
    ///             min_bitrate_kbps: 1_000,
    ///             bitrate_kbps: 12_000,
    ///             max_bitrate_kbps: 16_000,
    ///         },
    ///     );
    ///     let session = nictus
    ///         .create_capture_media_session(
    ///             config,
    ///             capture,
    ///             Signaling,
    ///         )
    ///         .await?;
    ///     Ok(())
    /// }
    /// ```
    pub async fn create_capture_media_session<H>(
        &self,
        mut config: MediaSessionConfig,
        capture: CaptureMediaSessionConfig,
        signaling: H,
    ) -> CaptureResult<CaptureMediaSession>
    where
        H: MediaSessionSignaling + 'static,
    {
        check_initialized()?;

        config.audio_enabled = capture.audio.is_some();

        let media = create_media_session(config, signaling, self.graphics.clone()).await?;

        CaptureMediaSession::attach(media, capture, self.graphics.clone())
    }
}
