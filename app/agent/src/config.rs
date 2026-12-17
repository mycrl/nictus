use std::{
    fs,
    path::{Path, PathBuf},
    str::FromStr,
    sync::Arc,
};

use anyhow::{Context, Result, bail};
use nictus_core::{AdapterSelection, codec::VideoCodecId, streamer::VideoResolution};
use serde::Deserialize;
use url::Url;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Broker {
    /// Broker base URL, for example `http://127.0.0.1:8080`.
    pub url: Url,
    /// Optional PEM-encoded CA certificate used to verify the broker.
    ///
    /// Public roots are always trusted. Configure this field when the broker
    /// uses a certificate issued by a private CA. The path is resolved from the
    /// directory containing `agent.toml`.
    pub ca_certificate: Option<PathBuf>,
    /// Heartbeat interval in seconds.
    #[serde(default = "Broker::default_heartbeat")]
    pub heartbeat_interval: u64,
    /// Reconnect delay after the gateway connection fails.
    #[serde(default = "Broker::default_reconnect")]
    pub reconnect_interval: u64,
}

impl Broker {
    fn default_heartbeat() -> u64 {
        10
    }

    fn default_reconnect() -> u64 {
        3
    }
}

/// Graphics-device selection settings.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct GraphicsConfig {
    /// `auto`, `default`, or a case-insensitive adapter name substring.
    ///
    /// `auto` probes hardware adapters and prefers the adapter with the best
    /// usable video encoder support. `default` uses the Windows default D3D11
    /// device. Any other value matches the DXGI adapter description.
    #[serde(default = "GraphicsConfig::default_adapter")]
    pub adapter: String,
}

impl GraphicsConfig {
    /// Resolves the configured value into a Core adapter-selection policy.
    pub fn adapter_selection(&self) -> AdapterSelection {
        let value = self.adapter.trim();

        match value.to_ascii_lowercase().as_str() {
            "auto" => AdapterSelection::Auto,
            "default" | "system-default" => AdapterSelection::SystemDefault,
            _ => AdapterSelection::Name(value.to_owned()),
        }
    }

    fn default_adapter() -> String {
        "auto".to_owned()
    }
}

impl Default for GraphicsConfig {
    fn default() -> Self {
        Self {
            adapter: Self::default_adapter(),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Capture {
    /// Monitor device name or friendly name used for streaming and snapshots.
    ///
    /// `None` uses the primary display. A configured display that is no longer
    /// available falls back to the primary display or the first active display.
    pub monitor: Option<String>,
    /// Whether Windows Graphics Capture includes the cursor.
    #[serde(default = "Capture::default_cursor")]
    pub cursor: bool,
    /// Whether Windows Graphics Capture draws its capture border.
    #[serde(default = "Capture::default_draw_border")]
    pub draw_border: bool,
    /// Output resolutions advertised to consoles.
    #[serde(default)]
    pub resolutions: Vec<VideoResolution>,
    /// Output frame rates advertised to consoles.
    #[serde(default)]
    pub frame_rates: Vec<u32>,
}

impl Capture {
    fn default_cursor() -> bool {
        false
    }

    fn default_draw_border() -> bool {
        true
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Snapshot {
    /// Whether the agent uploads periodic console previews.
    #[serde(default = "Snapshot::default_enable")]
    pub enabled: bool,
    /// Delay between screenshot uploads.
    #[serde(default = "Snapshot::default_interval")]
    pub interval: u64,
}

impl Snapshot {
    fn default_enable() -> bool {
        true
    }

    fn default_interval() -> u64 {
        60
    }
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            enabled: Self::default_enable(),
            interval: Self::default_interval(),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Audio {
    /// Enable WASAPI output-loopback capture.
    #[serde(default = "Audio::default_enable")]
    pub enabled: bool,
    /// Output device name used for loopback capture.
    ///
    /// `None` uses the Windows default output device. A configured device that
    /// is no longer available also falls back to the default.
    pub device: Option<String>,
}

impl Audio {
    fn default_enable() -> bool {
        true
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Input {
    /// Whether the console may inject mouse and keyboard events.
    #[serde(default = "Input::default_enable")]
    pub enabled: bool,
}

impl Input {
    fn default_enable() -> bool {
        true
    }
}

impl Default for Input {
    fn default() -> Self {
        Self {
            enabled: Self::default_enable(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct VideoCodec {
    pub id: VideoCodecId,
    /// Exact encoder implementation names selected per codec.
    pub encoder: Option<String>,
}

impl FromStr for VideoCodec {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (id, encoder) = match value.split_once('=') {
            Some((id, encoder)) => (id, Some(encoder)),
            None => (value, None),
        };

        let id = id
            .parse::<VideoCodecId>()
            .map_err(|e| format!("Invalid video codec: {e}"))?;

        let encoder = encoder.map(str::to_owned);
        if encoder.as_deref() == Some("") {
            return Err("Encoder name cannot be empty".to_owned());
        }

        Ok(Self { id, encoder })
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Streaming {
    /// Number of candidates gathered before the offer is sent.
    #[serde(default = "Streaming::default_ice_candidate_pool_size")]
    pub ice_candidate_pool_size: u8,
    /// Video codecs advertised to consoles.
    #[serde(default = "Streaming::default_codecs")]
    pub codecs: Vec<VideoCodec>,
}

impl Streaming {
    fn default_ice_candidate_pool_size() -> u8 {
        4
    }

    fn default_codecs() -> Vec<VideoCodec> {
        vec![
            VideoCodec {
                id: VideoCodecId::AVC,
                encoder: None,
            },
            VideoCodec {
                id: VideoCodecId::HEVC,
                encoder: None,
            },
            VideoCodec {
                id: VideoCodecId::AV1,
                encoder: None,
            },
        ]
    }
}

impl Default for Streaming {
    fn default() -> Self {
        Self {
            ice_candidate_pool_size: Self::default_ice_candidate_pool_size(),
            codecs: Self::default_codecs(),
        }
    }
}

/// Agent runtime configuration.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Config {
    /// Worker executable launched inside each interactive user Session.
    ///
    /// When omitted, the worker is resolved beside `agent-service.exe`.
    /// An explicitly configured relative path is resolved from the directory
    /// containing `agent.toml`.
    #[serde(default = "Config::default_agent_worker_executable")]
    pub agent_worker_executable: PathBuf,
    /// Name shown to consoles.
    pub name: String,
    /// Gateway broker connection.
    pub broker: Broker,
    /// Graphics-device selection.
    #[serde(default)]
    pub graphics: GraphicsConfig,
    /// Screen capture settings.
    pub capture: Capture,
    /// Periodic console snapshot settings.
    #[serde(default)]
    pub snapshot: Snapshot,
    /// System-audio loopback settings.
    pub audio: Audio,
    /// Console mouse and keyboard injection.
    #[serde(default)]
    pub input: Input,
    /// WebRTC networking settings.
    #[serde(default)]
    pub streaming: Streaming,
}

impl Config {
    /// Loads and validates one TOML configuration file.
    pub fn load(path: impl AsRef<Path>) -> Result<Arc<Self>> {
        let path = fs::canonicalize(path.as_ref())
            .with_context(|| format!("failed to open {}", path.as_ref().display()))?;
        let mut config: Self = toml::from_str(&fs::read_to_string(&path)?)?;

        if let Some(parent) = path.parent() {
            config.resolve_paths(parent);
        }

        {
            if config.name.trim().is_empty() {
                bail!("name must not be empty");
            }

            if !matches!(config.broker.url.scheme(), "http" | "https") {
                bail!("broker.url must use http or https");
            }

            if config.broker.heartbeat_interval == 0 {
                bail!("broker.heartbeat-interval must be greater than zero");
            }

            if config.broker.reconnect_interval == 0 {
                bail!("broker.reconnect-interval must be greater than zero");
            }

            if let Some(certificate) = &config.broker.ca_certificate {
                if config.broker.url.scheme() != "https" {
                    bail!("broker.ca-certificate requires an https broker.url");
                }

                if !certificate.is_file() {
                    bail!(
                        "broker.ca-certificate does not exist or is not a file: {}",
                        certificate.display()
                    );
                }
            }

            if !config.agent_worker_executable.is_file() {
                bail!(
                    "agent-worker-executable does not exist or is not a file: {}",
                    config.agent_worker_executable.display()
                );
            }

            if config.graphics.adapter.trim().is_empty() {
                bail!("graphics.adapter must not be empty");
            }

            if config.snapshot.enabled && config.snapshot.interval == 0 {
                bail!("snapshot.interval must be greater than zero");
            }

            if config.capture.resolutions.is_empty() {
                bail!("capture.resolutions must not be empty");
            }

            if config
                .capture
                .resolutions
                .iter()
                .any(|resolution| resolution.width == 0 || resolution.height == 0)
            {
                bail!("capture.resolutions must be greater than zero");
            }

            if config.capture.resolutions.iter().any(|resolution| {
                !resolution.width.is_multiple_of(2) || !resolution.height.is_multiple_of(2)
            }) {
                bail!("capture.resolutions must have even dimensions");
            }

            if config.capture.frame_rates.is_empty() {
                bail!("capture.frame-rates must not be empty");
            }

            if config
                .capture
                .frame_rates
                .iter()
                .any(|frame_rate| !(1..=1000).contains(frame_rate))
            {
                bail!("capture.frame-rates must be between 1 and 1000");
            }

            if config.streaming.codecs.is_empty() {
                bail!("streaming.codecs must not be empty");
            }

            if config.streaming.codecs.iter().any(|codec| {
                codec
                    .encoder
                    .as_deref()
                    .is_some_and(|encoder| encoder.trim().is_empty())
            }) {
                bail!("streaming.codecs encoder names must not be empty");
            }
        }

        Ok(config.into())
    }

    fn default_agent_worker_executable() -> PathBuf {
        std::env::current_exe()
            .ok()
            .and_then(|executable| {
                executable
                    .parent()
                    .map(|directory| directory.join("agent-worker.exe"))
            })
            .unwrap_or_else(|| PathBuf::from("agent-worker.exe"))
    }

    fn resolve_paths(&mut self, base: &Path) {
        if self.agent_worker_executable.is_relative() {
            self.agent_worker_executable = base.join(&self.agent_worker_executable);
        }

        if let Some(certificate) = &mut self.broker.ca_certificate
            && certificate.is_relative()
        {
            *certificate = base.join(&*certificate);
        }
    }
}
