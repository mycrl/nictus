//! Session creation and signaling adapters for monitor and game sources.
//!
//! A session always has one Gateway-facing [`Signaling`] endpoint. Monitor
//! sessions pass it to Core as the implementation of
//! [`MediaSessionSignaling`]; game sessions translate the same signals across
//! the named-pipe bridge managed by [`child`].

mod child;

use std::sync::Arc;

use anyhow::{Result, anyhow};
use nictus_core::{
    Nictus,
    capture::{
        audio::AudioCaptureOptions,
        video::{CaptureInfo, list_monitors},
    },
    codec::{VideoCodec, VideoCodecId},
    graphics::Graphics,
    session::{
        MediaSessionConfig, MediaSessionSignaling, MediaSessionState, Signal, VideoStreamConfig,
        capture::{CaptureMediaSession, CaptureMediaSessionConfig},
        encoder::VideoCodecCatalog,
    },
};

use nictus_gateway::{SessionOptions, Signal as ISignal, async_trait};
use tokio::sync::{
    Mutex,
    mpsc::{UnboundedReceiver, UnboundedSender},
};

use self::child::{Child, ChildLauncher};
use super::compatible::Convert;
use crate::configure::{Config, Source};

impl Config {
    /// Resolves the globally configured encoder for one requested codec.
    ///
    /// Core accepts `Option<VideoCodec>` to allow automatic selection, but this
    /// Agent configuration names an encoder for every codec. A successful
    /// lookup therefore always returns `Some`; a disabled codec or unavailable
    /// implementation is an error.
    fn encoder_implementation(
        &self,
        codec_id: VideoCodecId,
        graphics: &Arc<Graphics>,
    ) -> Result<Option<VideoCodec>> {
        let Some(selected) = self.codecs.iter().find(|it| it.id == codec_id) else {
            return Err(anyhow!("codec {codec_id:?} is disabled in codecs"));
        };

        VideoCodecCatalog::encoder_implementations(selected.id, graphics)
            .into_iter()
            .find(|implementation| {
                implementation.codec_id() == selected.id
                    && implementation.encoder_name() == selected.encoder
            })
            .map(Some)
            .ok_or_else(|| {
                anyhow!(
                    "unsupported encoder `{}` for {:?}",
                    selected.encoder,
                    codec_id
                )
            })
    }
}

/// Gateway-facing signaling endpoint for one Agent media session.
///
/// The Console is always the offerer for Agent sessions, so this type receives
/// remote offers, answers, and ICE candidates from the RPC input stream and
/// queues local signals for the RPC output stream.
pub struct Signaling {
    /// Outbound Gateway signal stream returned by the session RPC handler.
    sender: UnboundedSender<ISignal>,
    /// Inbound Gateway signal stream. The mutex allows `recv_signal` to take
    /// `&self`, as required by [`MediaSessionSignaling`].
    receiver: Mutex<UnboundedReceiver<ISignal>>,
}

impl Signaling {
    /// Creates one signaling bridge from the RPC input and output channels.
    pub fn new(sender: UnboundedSender<ISignal>, receiver: UnboundedReceiver<ISignal>) -> Self {
        Self {
            sender,
            receiver: Mutex::new(receiver),
        }
    }
}

#[async_trait]
impl MediaSessionSignaling for Signaling {
    /// Queues one local signal for the session RPC output stream.
    fn on_signal(&self, signal: Signal) {
        let _ = self.sender.send(signal.convert());
    }

    /// Waits for the next remote signal from the Broker or Console.
    async fn recv_signal(&self) -> Option<Signal> {
        self.receiver
            .lock()
            .await
            .recv()
            .await
            .map(|it| it.convert())
    }

    /// Logs media-stream state changes; Core sessions do not send state
    /// transitions on the separate Gateway signal channel.
    #[allow(unused_variables)]
    fn on_state_change(&self, state: MediaSessionState) {
        tracing::info!("media stream state change, state = {state:?}");
    }

    /// Logs asynchronous media failures emitted by a bridge or Core session.
    #[allow(unused_variables)]
    fn on_error(&self, message: &str) {
        tracing::warn!("media stream returned an error, error = {message}");
    }
}

/// Owns the resources shared by every session created on one Agent connection.
///
/// `core` is the process-wide D3D11/WebRTC runtime for monitor capture.
/// `launcher` owns the named-pipe listener used by game bridge processes.
pub struct StreamSessionManager {
    config: Config,
    launcher: ChildLauncher,
    core: Nictus,
}

impl StreamSessionManager {
    /// Creates the shared Core runtime and game bridge listener.
    ///
    /// The caller must initialize Core first. The bridge listener uses the
    /// process-wide pipe name and therefore can be created only once for this
    /// Agent process.
    pub fn new(config: Config) -> Result<Self> {
        Ok(Self {
            core: Nictus::new_with_adapter_selection(config.graphics.adapter.clone())?,
            launcher: ChildLauncher::new()?,
            config,
        })
    }

    /// Opens one configured monitor or launches one configured game.
    ///
    /// The requested codec, resolution, frame rate, bitrate, and optional ICE
    /// server come from the Broker's [`SessionOptions`]. The selected source
    /// ID is matched across both monitor and game entries before any capture or
    /// process is created.
    pub async fn create_session(
        &self,
        options: SessionOptions,
        signaling: Signaling,
    ) -> Result<StreamSession> {
        let monitors = list_monitors()?;

        let source = self
            .config
            .sources
            .iter()
            .find(|item| match item {
                Source::Game(item) => item.id == options.source_id,
                Source::Monitor(item) => item.id == options.source_id,
            })
            .ok_or_else(|| anyhow!("not found the source, id = {}", options.source_id))?;

        // The Console creates the initial WebRTC offer. Core and bridge
        // sessions therefore answer that offer instead of starting one here.
        let mut media_config = MediaSessionConfig {
            id: uuid::Uuid::new_v4().to_string(),
            ice_servers: options
                .ice_server
                .map(|item| vec![item.convert()])
                .unwrap_or_default(),
            video: VideoStreamConfig {
                codec: options.codec.convert(),
                resolution: options.resolution.convert(),
                fps: options.frame_rate,
                min_bitrate_kbps: options.min_bitrate_kbps,
                bitrate_kbps: options.bitrate_kbps,
                max_bitrate_kbps: options.max_bitrate_kbps,
            },
            encoder_implementation: self
                .config
                .encoder_implementation(options.codec.convert(), self.core.graphics())?,
            audio_enabled: false,
            ice_candidate_pool_size: 4,
            active_offer: false,
            pacer_burst_interval_ms: None,
            field_trials: None,
        };

        match source {
            Source::Monitor(monitor) => {
                media_config.audio_enabled = monitor.audio;

                // An omitted name means the current primary display. A named
                // monitor is resolved to the matching GDI device handle.
                let session = self
                    .core
                    .create_capture_media_session(
                        media_config,
                        CaptureMediaSessionConfig {
                            target: CaptureInfo::Monitor(if let Some(ref name) = monitor.name {
                                monitors
                                    .iter()
                                    .find(|monitor| &monitor.device_name == name)
                                    .ok_or_else(|| anyhow!("not found the monitor, name = {name}"))?
                                    .clone()
                            } else {
                                monitors
                                    .iter()
                                    .find(|item| item.primary)
                                    .ok_or_else(|| anyhow!("no active monitor available"))?
                                    .clone()
                            }),
                            audio: if monitor.audio {
                                Some(AudioCaptureOptions::default())
                            } else {
                                None
                            },
                            cursor: monitor.cursor,
                            draw_border: monitor.draw_border,
                            input_enabled: monitor.input,
                        },
                        signaling,
                    )
                    .await?;

                Ok(StreamSession::CaptureSession(Some(Box::new(session))))
            }
            Source::Game(game) => {
                media_config.audio_enabled = game.audio;

                // The game bridge owns capture, audio, input, and WebRTC. The
                // Agent only launches it and relays signaling.
                Ok(StreamSession::Game(Some(
                    self.launcher
                        .create_child(media_config, game, signaling)
                        .await?,
                )))
            }
        }
    }
}

/// Live media resource owned by one RPC session.
///
/// The `Option` allows [`StreamSession::close`] to release the resource
/// explicitly and makes repeated close calls harmless after it has been taken.
pub enum StreamSession {
    /// A WGC capture session running in this Agent process.
    CaptureSession(Option<Box<CaptureMediaSession>>),
    /// A bridge-controlled game process and its signaling pump.
    Game(Option<Child>),
}

impl StreamSession {
    /// Drops the active resource, closing Core capture or terminating the game
    /// process when it is the last owner.
    pub async fn close(&mut self) {
        match self {
            Self::CaptureSession(item) => drop(item.take()),
            Self::Game(item) => drop(item.take()),
        }
    }
}
