use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use garde::Validate;
use nictus_gateway::{
    GameIntegration, Session as SessionConfig, SignalInput, SignalOutput, VideoCodec,
};
use serde::Deserialize;
use tokio::sync::OwnedSemaphorePermit;

use crate::{config::Config, session::Convert};

use super::{
    bridge::{BridgeCapabilities, BridgeClient},
    process::{GameProcess, PipeIdentity},
    session::GameSession,
};

/// One configured game that can be launched for a single active session.
#[derive(Debug, Clone, Deserialize, Validate)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct GameDefinition {
    /// Stable identifier used by Broker and Console.
    #[garde(length(min = 1))]
    pub id: String,
    /// Optional display name; defaults to the executable file stem.
    #[serde(default)]
    #[garde(length(min = 1))]
    pub name: Option<String>,
    /// Game executable path.
    #[garde(custom(validate_executable))]
    pub executable: PathBuf,
    /// Ordered command-line arguments passed to the game.
    #[serde(default)]
    #[garde(skip)]
    pub arguments: Vec<String>,
    /// WGC fallback or Unreal bridge integration.
    #[serde(default = "default_game_integration")]
    #[garde(skip)]
    pub integration: GameIntegration,
}

impl GameDefinition {
    /// Returns the configured display name or a fallback derived from the
    /// executable or ID.
    pub fn display_name(&self) -> String {
        self.name
            .clone()
            .or_else(|| {
                self.executable
                    .file_stem()
                    .map(|name| name.to_string_lossy().into_owned())
                    .filter(|name| !name.is_empty())
            })
            .unwrap_or_else(|| self.id.clone())
    }
}

/// Launcher for one bridge-backed Agent game.
pub struct Game {
    config: Config,
    definition: GameDefinition,
}

impl Game {
    pub fn new(config: Config, definition: GameDefinition) -> Self {
        Self { config, definition }
    }

    /// Launches the game and opens the requested bridge-backed media session.
    pub async fn open_session(
        self,
        session: SessionConfig,
        input: SignalInput,
        permit: OwnedSemaphorePermit,
    ) -> Result<SignalOutput> {
        let identity = PipeIdentity::create()?;
        let server = identity.create_server()?;
        let executable = &self.definition.executable;

        tracing::info!(
            game_id = %self.definition.id,
            game = %executable.display(),
            bridge_pipe = %identity.path,
            "launching bridge-backed game for session"
        );

        let mut process = GameProcess::launch(executable, &self.definition.arguments, &identity)?;
        let bridge = tokio::select! {
            result = BridgeClient::accept(server, &identity.token) => result?,
            reason = process.closed() => bail!(reason),
        };

        self.validate_bridge(bridge.capabilities(), &session)?;

        let audio_enabled = self.config.capture.monitor.audio && bridge.capabilities().audio;
        if self.config.capture.monitor.audio && !audio_enabled {
            tracing::warn!(
                game_id = %self.definition.id,
                "audio was requested but the game bridge does not support audio"
            );
        }

        tracing::info!(
            game_id = %self.definition.id,
            session_id = %session.id,
            audio_enabled,
            "game bridge ready for session"
        );

        GameSession::new(bridge, audio_enabled)
            .open(session, input, process, permit)
            .await
    }

    fn validate_bridge(&self, bridge: &BridgeCapabilities, session: &SessionConfig) -> Result<()> {
        if !bridge.shared_texture || !bridge.shared_texture_api.eq_ignore_ascii_case("d3d12") {
            bail!("the game bridge does not provide the required D3D12 shared texture path");
        }

        let enabled = self
            .config
            .codecs
            .iter()
            .map(|codec| codec.id.convert())
            .collect::<Vec<_>>();
        let supported = bridge
            .video_codecs
            .iter()
            .filter_map(|codec| match codec.to_ascii_lowercase().as_str() {
                "avc" | "h264" => Some(VideoCodec::AVC),
                "hevc" | "h265" => Some(VideoCodec::HEVC),
                "av1" => Some(VideoCodec::AV1),
                _ => None,
            })
            .collect::<Vec<_>>();

        if !enabled.contains(&session.settings.codec)
            || !supported.contains(&session.settings.codec)
        {
            bail!(
                "the game bridge does not support the selected codec {:?}",
                session.settings.codec
            );
        }

        Ok(())
    }
}

fn default_game_integration() -> GameIntegration {
    GameIntegration::Wgc
}

fn validate_executable(path: &Path, _: &()) -> garde::Result {
    if path.as_os_str().is_empty() {
        Err(garde::Error::new("executable path cannot be empty"))
    } else {
        Ok(())
    }
}
