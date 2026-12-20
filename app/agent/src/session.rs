use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use futures_channel::mpsc::Sender;
use futures_util::StreamExt;
use nictus_core::{
    Nictus,
    adapter::VideoCodecCatalog,
    capture::audio::{AudioCaptureOptions, list_audio_devices},
    codec::{VideoCodec as VideoCodecImplementation, VideoCodecId, VideoCodecType},
    desktop::{DesktopMediaSession, DesktopMediaSessionConfig},
    graphics::Graphics,
    session::{
        self, IceCandidate, IceServer, SessionDescription, SessionDescriptionType, SessionInfo,
        VideoSettings,
    },
    streamer::VideoResolution,
};

use nictus_gateway::{
    self as gateway, RTCIceCandidate, RTCSessionDescription, RTCSessionDescriptionType,
};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::{Args, monitor::Monitor};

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

impl Args {
    fn encoder_implementation(
        &self,
        codec_id: VideoCodecId,
        graphics: &Arc<Graphics>,
    ) -> Result<Option<VideoCodecImplementation>> {
        let Some(selected) = self.stream_codecs.iter().find(|it| it.id == codec_id) else {
            return Err(anyhow!("codec {codec_id:?} is disabled in stream_codecs"));
        };

        let Some(ref name) = selected.encoder else {
            return Ok(None);
        };

        VideoCodecCatalog::encoder_implementations(selected.id, graphics)
            .into_iter()
            .find(|implementation| {
                implementation.ty() == VideoCodecType::Encoder(selected.id)
                    && implementation.codec_name() == name
            })
            .map(Some)
            .ok_or_else(|| anyhow!("unsupported encoder `{name}` for {codec_id:?}"))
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
        args: &Args,
        nictus: Arc<Nictus>,
    ) -> Result<()> {
        let session_id = session.id.clone();

        std::thread::Builder::new()
            .name(format!("nictus-session-{session_id}"))
            .spawn({
                let args = args.clone();
                let thread_session_id = session_id.clone();

                move || {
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
                            AgentMediaSessionRuntime::new(output, session, &args, nictus)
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
        args: &Args,
        codec: gateway::VideoCodec,
        graphics: &Arc<Graphics>,
    ) -> Result<(session::MediaSessionConfig, DesktopMediaSessionConfig)> {
        let monitor = Monitor::find(args.capture_monitor.as_deref())?;
        let audio = if args.audio {
            let device = match (args.audio_device.as_deref(), list_audio_devices()) {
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
        media.ice_candidate_pool_size = args.stream_ice_candidate_pool_size;
        media.encoder_implementation = args.encoder_implementation(codec.convert(), graphics)?;

        let mut desktop = DesktopMediaSessionConfig::new(monitor);
        desktop.audio = audio;
        desktop.input_enabled = args.input;
        desktop.cursor = args.capture_cursor;
        desktop.draw_border = args.capture_draw_border;

        Ok((media, desktop))
    }
}

struct AgentMediaSessionRuntime {
    media: DesktopMediaSession,
    failures: UnboundedReceiver<String>,
}

impl AgentMediaSessionRuntime {
    async fn new(
        output: Sender<gateway::Signal>,
        session: gateway::Session,
        args: &Args,
        nictus: Arc<Nictus>,
    ) -> Result<Self> {
        let session_id = session.id.clone();

        let (failure_tx, failures) = unbounded_channel();
        let (media_config, desktop_config) =
            AgentMediaSession::media_config(args, session.settings.codec, nictus.graphics())?;

        let media = nictus
            .create_desktop_media_session(
                media_config,
                desktop_config,
                session.convert(),
                SessionSignaling {
                    outbound: output,
                    failures: failure_tx,
                    session_id,
                },
            )
            .await?;

        Ok(Self { media, failures })
    }

    async fn run(mut self, mut input: gateway::SignalInput) -> Result<()> {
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
            }
        }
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
