use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result, anyhow, bail};
use futures_channel::mpsc::Sender;
use futures_util::StreamExt;
use nictus_core::{
    Nictus,
    capture::audio::{AudioCaptureOptions, list_audio_devices},
    capture::video::{CaptureInfo, WindowId, find_window_for_processes, list_monitors},
    codec::{VideoCodec as VideoCodecImplementation, VideoCodecId},
    graphics::Graphics,
    rtc::VideoResolution,
    session::{
        self, IceCandidate, IceServer, SessionDescription, SessionDescriptionType, SessionInfo,
        VideoSettings,
        capture::{CaptureMediaSession, CaptureMediaSessionConfig},
        encoder::VideoCodecCatalog,
    },
};

use nictus_gateway::{
    self as gateway, RTCIceCandidate, RTCSessionDescription, RTCSessionDescriptionType,
    SignalInput, SignalOutput,
};

use parking_lot::Mutex;
use tokio::sync::{
    OwnedSemaphorePermit,
    mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
};
use windows::Win32::Foundation::HWND;

use crate::{
    config::Config,
    game::{GameDefinition, GameProcess, activate_window, is_window_open},
};

const ICE_CANDIDATE_POOL_SIZE: u8 = 4;

pub trait Convert<T>: Sized {
    /// Converts this type into the (usually inferred) input type.
    fn convert(self) -> T;
}

macro_rules! impl_convert {
    // Standard Field Enumeration
    (
        enum ($a:path), ($b:path) {
            $($variant:ident),* $(,)?
        }
    ) => {
        impl Convert<$b> for $a {
            fn convert(self) -> $b {
                match self {
                    $(Self::$variant => <$b>::$variant,)*
                }
            }
        }

        impl Convert<$a> for $b {
            fn convert(self) -> $a {
                match self {
                    $(Self::$variant => <$a>::$variant,)*
                }
            }
        }
    };

    // Single-field tuple enum
    (
        tuple ($a:path), ($b:path) {
            $($variant:ident),* $(,)?
        }
    ) => {
        impl Convert<$b> for $a {
            fn convert(self) -> $b {
                match self {
                    $(Self::$variant(value) => <$b>::$variant(value.convert()),)*
                }
            }
        }

        impl Convert<$a> for $b {
            fn convert(self) -> $a {
                match self {
                    $(Self::$variant(value) => <$a>::$variant(value.convert()),)*
                }
            }
        }
    };

    // struct
    (
        struct ($a:path), ($b:path) {
            $($field:ident $(=> $convert:ident)?),* $(,)?
        }
    ) => {
        impl Convert<$b> for $a {
            fn convert(self) -> $b {
                $b {
                    $($field: self.$field $(.$convert())?,)*
                }
            }
        }

        impl Convert<$a> for $b {
            fn convert(self) -> $a {
                $a {
                    $($field: self.$field $(.$convert())?,)*
                }
            }
        }
    };
}

impl_convert! {
    enum (RTCSessionDescriptionType), (SessionDescriptionType) {
        Offer,
        PrAnswer,
        Answer,
        Rollback,
    }
}

impl_convert! {
    enum (gateway::VideoCodec), (VideoCodecId) {
        AVC,
        AV1,
        HEVC,
    }
}

impl_convert! {
    tuple (gateway::Signal), (session::Signal) {
        Offer,
        Answer,
        IceCandidate,
    }
}

impl_convert! {
    struct (RTCIceCandidate), (IceCandidate) {
        candidate,
        sdp_mid,
        sdp_mline_index,
    }
}

impl_convert! {
    struct (RTCSessionDescription), (SessionDescription) {
        sdp,
        kind => convert,
    }
}

impl Convert<SessionInfo> for gateway::Session {
    fn convert(self) -> SessionInfo {
        SessionInfo {
            id: self.id.clone(),
            settings: VideoSettings {
                codec: self.settings.codec.convert(),
                resolution: VideoResolution {
                    width: self.settings.resolution.width,
                    height: self.settings.resolution.height,
                },
                fps: self.settings.fps,
                bitrate_kbps: self.settings.bitrate_kbps,
            },
            ice_servers: self
                .ice_servers
                .iter()
                .cloned()
                .map(|server| IceServer {
                    urls: server.urls,
                    username: server.username,
                    credential: server.credential,
                })
                .collect(),
        }
    }
}

impl Config {
    fn encoder_implementation(
        &self,
        codec_id: VideoCodecId,
        graphics: &Arc<Graphics>,
    ) -> Result<Option<VideoCodecImplementation>> {
        let Some(selected) = self.codecs.iter().find(|it| it.id == codec_id) else {
            return Err(anyhow!("codec {codec_id:?} is disabled in codecs"));
        };

        let Some(ref name) = selected.encoder else {
            return Ok(None);
        };

        VideoCodecCatalog::encoder_implementations(selected.id, graphics)
            .into_iter()
            .find(|implementation| {
                implementation.codec_id() == selected.id && implementation.codec_name() == name
            })
            .map(Some)
            .ok_or_else(|| anyhow!("unsupported encoder `{name}` for {codec_id:?}"))
    }
}

/// Lazily initialized WGC capture runtime shared by desktop and game sessions.
#[derive(Clone)]
pub struct WgcRuntime {
    config: Config,
    nictus: Arc<Mutex<Option<Arc<Nictus>>>>,
}

impl WgcRuntime {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            nictus: Arc::new(Mutex::new(None)),
        }
    }

    /// Opens the primary display as one desktop media session.
    pub fn open_desktop_session(
        &self,
        input: SignalInput,
        session: gateway::Session,
        permit: OwnedSemaphorePermit,
    ) -> Result<SignalOutput> {
        if !self.config.capture.monitor.enabled {
            bail!("desktop streaming is disabled on this agent");
        }

        let nictus = self.nictus()?;
        tracing::info!(session_id = %session.id, "opening desktop media session");

        let (output, receiver) = futures_channel::mpsc::channel(32);
        AgentMediaSession::spawn(output, input, session, &self.config, nictus, None, permit)?;

        Ok(Box::pin(receiver.map(Ok)) as SignalOutput)
    }

    /// Launches one WGC game and opens its media session while retaining the
    /// single-session permit.
    pub fn open_game_session(
        &self,
        definition: GameDefinition,
        input: SignalInput,
        session: gateway::Session,
        permit: OwnedSemaphorePermit,
    ) -> Result<SignalOutput> {
        let nictus = self.nictus()?;

        tracing::info!(
            game_id = %definition.id,
            game = %definition.executable.display(),
            session_id = %session.id,
            "launching WGC game for session"
        );

        let process =
            GameProcess::launch_without_bridge(&definition.executable, &definition.arguments)?;
        let (output, receiver) = futures_channel::mpsc::channel(32);
        AgentMediaSession::spawn(
            output,
            input,
            session,
            &self.config,
            nictus,
            Some(process),
            permit,
        )?;

        Ok(Box::pin(receiver.map(Ok)) as SignalOutput)
    }

    fn nictus(&self) -> Result<Arc<Nictus>> {
        let mut cached = self.nictus.lock();
        if let Some(nictus) = cached.as_ref() {
            return Ok(nictus.clone());
        }

        if !nictus_core::initialize() {
            bail!("failed to initialize the Nictus SDK for WGC capture");
        }

        let nictus = Arc::new(Nictus::new_with_adapter_selection(
            self.config.graphics.adapter.clone(),
        )?);
        *cached = Some(nictus.clone());

        Ok(nictus)
    }
}

/// One agent-side SDK media session running on a dedicated runtime thread.
pub struct AgentMediaSession;

impl AgentMediaSession {
    /// Spawns a session driven by one console signal stream.
    pub fn spawn(
        output: Sender<gateway::Signal>,
        input: gateway::SignalInput,
        session: gateway::Session,
        config: &Config,
        nictus: Arc<Nictus>,
        process: Option<GameProcess>,
        permit: OwnedSemaphorePermit,
    ) -> Result<()> {
        let session_id = session.id.clone();

        std::thread::Builder::new()
            .name(format!("nictus-session-{session_id}"))
            .spawn({
                let config = config.clone();
                let thread_session_id = session_id.clone();

                move || {
                    let _permit = permit;
                    let runtime = match tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    {
                        Ok(runtime) => runtime,
                        Err(error) => {
                            tracing::error!(
                                session_id = %thread_session_id,
                                %error,
                                "failed to create session runtime"
                            );

                            return;
                        }
                    };

                    runtime.block_on(async move {
                        let result = async {
                            AgentMediaSessionRuntime::new(output, session, &config, nictus, process)
                                .await?
                                .run(input)
                                .await
                        }
                        .await;

                        if let Err(error) = result {
                            tracing::error!(
                                session_id = %thread_session_id,
                                %error,
                                "media session failed"
                            );
                        }
                    });
                }
            })
            .context("failed to spawn session thread")?;

        Ok(())
    }

    fn media_config(
        config: &Config,
        codec: gateway::VideoCodec,
        graphics: &Arc<Graphics>,
        target: CaptureInfo,
    ) -> Result<(session::MediaSessionConfig, CaptureMediaSessionConfig)> {
        let audio = if config.capture.monitor.audio {
            let device = match (
                config.capture.monitor.audio_device.as_deref(),
                list_audio_devices(),
            ) {
                (Some(requested), Ok(devices))
                    if devices.iter().any(|device| device.name == requested) =>
                {
                    Some(requested.to_owned())
                }
                (Some(requested), Ok(_)) => {
                    tracing::warn!(
                        %requested,
                        "configured audio device is unavailable; using default"
                    );

                    None
                }
                (Some(requested), Err(error)) => {
                    tracing::warn!(%error, "failed to enumerate audio devices");

                    Some(requested.to_owned())
                }
                (None, Err(error)) => {
                    tracing::warn!(%error, "failed to enumerate audio devices");

                    None
                }
                (None, Ok(_)) => None,
            };

            Some(AudioCaptureOptions {
                device,
                ..Default::default()
            })
        } else {
            None
        };

        let mut media = session::MediaSessionConfig::new();
        media.ice_candidate_pool_size = ICE_CANDIDATE_POOL_SIZE;
        media.encoder_implementation = config.encoder_implementation(codec.convert(), graphics)?;

        let mut capture = CaptureMediaSessionConfig::new(target);
        capture.audio = audio;
        capture.input_enabled = config.capture.monitor.input;
        capture.cursor = config.capture.monitor.cursor;
        capture.draw_border = config.capture.monitor.draw_border;

        Ok((media, capture))
    }
}

struct AgentMediaSessionRuntime {
    media: CaptureMediaSession,
    process: Option<GameProcess>,
    window: Option<WindowId>,
    failures: UnboundedReceiver<String>,
}

impl AgentMediaSessionRuntime {
    async fn new(
        output: Sender<gateway::Signal>,
        session: gateway::Session,
        config: &Config,
        nictus: Arc<Nictus>,
        process: Option<GameProcess>,
    ) -> Result<Self> {
        let session_id = session.id.clone();
        let (target, process, window) = if let Some(process) = process {
            let window = wait_for_game_window(&process).await?;
            let window_id = window.id;

            activate_window(HWND(window_id.raw_hwnd()));
            tracing::info!(
                session_id = %session_id,
                target = ?session.target,
                title = %window.title,
                process_id = window.process_id,
                width = window.width,
                height = window.height,
                "attached WGC capture to game window"
            );

            (CaptureInfo::Window(window), Some(process), Some(window_id))
        } else {
            let monitor = list_monitors()
                .context("failed to enumerate displays")?
                .into_iter()
                .find(|monitor| monitor.primary)
                .context("no active display is available")?;

            tracing::info!(
                session_id = %session_id,
                monitor = %monitor.name,
                width = monitor.width,
                height = monitor.height,
                "attached WGC capture to desktop"
            );

            (CaptureInfo::Monitor(monitor), None, None)
        };

        let (failure_tx, failures) = unbounded_channel();
        let (media_config, capture_config) = AgentMediaSession::media_config(
            config,
            session.settings.codec,
            nictus.graphics(),
            target,
        )?;

        let media = nictus
            .create_capture_media_session(
                media_config,
                capture_config,
                session.convert(),
                SessionSignaling {
                    outbound: output,
                    failures: failure_tx,
                    session_id,
                },
            )
            .await?;

        Ok(Self {
            media,
            process,
            window,
            failures,
        })
    }

    async fn run(mut self, mut input: gateway::SignalInput) -> Result<()> {
        let mut check = tokio::time::interval(Duration::from_millis(250));
        check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            tokio::select! {
                signal = input.next() => {
                    let Some(signal) = signal else {
                        return Ok(());
                    };

                    self.media.on_signal(signal.convert()).await?;
                }
                failure = self.failures.recv() => {
                    return failure.map_or(Ok(()), |message| Err(anyhow::anyhow!(message)));
                }
                _ = check.tick() => {
                    if let (Some(process), Some(window)) = (&self.process, self.window) {
                        if process.has_exited() {
                            bail!("game process exited: {}", process.exit_reason());
                        }

                        if !is_window_open(HWND(window.raw_hwnd())) {
                            bail!("the captured game window closed");
                        }
                    }
                }
            }
        }
    }
}

async fn wait_for_game_window(
    process: &GameProcess,
) -> Result<nictus_core::capture::video::WindowInfo> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);

    loop {
        if process.has_exited() {
            bail!(
                "game exited before opening a capture window: {}",
                process.exit_reason()
            );
        }

        let process_ids = process.process_ids()?;
        if let Some(window) = find_window_for_processes(&process_ids)? {
            return Ok(window);
        }

        if tokio::time::Instant::now() >= deadline {
            bail!("timed out waiting for the game window");
        }

        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

struct SessionSignaling {
    outbound: Sender<gateway::Signal>,
    failures: UnboundedSender<String>,
    session_id: String,
}

impl session::MediaSessionSignaling for SessionSignaling {
    fn on_signal(&self, signal: session::Signal) {
        if let Err(error) = self.outbound.clone().try_send(signal.convert()) {
            tracing::warn!(
                session_id = %self.session_id,
                error = ?error,
                "failed to queue WebRTC signal"
            );
        }
    }

    fn on_state_change(&self, state: session::MediaSessionState) {
        match state {
            session::MediaSessionState::Connected => {
                tracing::info!(session_id = %self.session_id, "media session connected");
            }
            session::MediaSessionState::Disconnected => {
                tracing::warn!(session_id = %self.session_id, "media session disconnected");
            }
            session::MediaSessionState::Failed => {
                let _ = self
                    .failures
                    .send("WebRTC peer connection failed".to_owned());
            }
            session::MediaSessionState::New
            | session::MediaSessionState::Connecting
            | session::MediaSessionState::Closed => {}
        }
    }

    fn on_error(&self, message: &str) {
        let _ = self.failures.send(message.to_owned());
    }
}
