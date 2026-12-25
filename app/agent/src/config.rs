use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    str::FromStr,
};

use anyhow::{Context, Result};
use garde::Validate;
use nictus_core::{AdapterSelection, codec::VideoCodecId, rtc::VideoResolution};
use serde::{Deserialize, Deserializer, de};
use tracing::level_filters::LevelFilter;
use url::Url;

use crate::game::GameDefinition;

const DEFAULT_BROKER_URL: &str = "http://localhost:8080";

/// Command-line entry point for the Agent configuration file.
#[derive(Debug)]
pub struct ConfigCommand {
    pub path: PathBuf,
}

impl ConfigCommand {
    pub fn parse() -> Self {
        use clap::Parser;

        #[derive(clap::Parser)]
        #[command(name = "agent", version, about = "Nictus headless streaming agent")]
        struct Command {
            /// Path to a TOML Agent configuration file.
            ///
            /// Defaults to `agent.toml` beside `agent.exe`.
            #[arg(short, long, value_name = "FILE")]
            config: Option<PathBuf>,
        }

        let command = Command::parse();
        let path = command.config.unwrap_or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|executable| {
                    executable
                        .parent()
                        .map(|directory| directory.join("agent.toml"))
                })
                .unwrap_or_else(|| PathBuf::from("agent.toml"))
        });

        Self { path }
    }
}

/// Complete runtime configuration loaded from one TOML file.
#[derive(Debug, Clone, Deserialize, Validate)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Config {
    /// Name shown to Consoles.
    #[garde(length(min = 1))]
    pub name: String,
    /// Logging behavior.
    #[serde(default)]
    #[garde(skip)]
    pub log: LogConfig,
    /// Broker connection settings.
    #[serde(default)]
    #[garde(skip)]
    pub broker: BrokerConfig,
    /// Graphics adapter selection for WGC media.
    #[serde(default)]
    #[garde(skip)]
    pub graphics: GraphicsConfig,
    /// Capture defaults and launchable games exposed by this Agent.
    #[serde(default)]
    #[garde(dive)]
    pub capture: CaptureConfig,
    /// Video codecs and encoder choices advertised by this Agent.
    #[serde(default = "default_codecs")]
    #[garde(length(min = 1), inner(custom(validate_codec_encoder)))]
    pub codecs: Vec<VideoCodec>,
}

impl Config {
    /// Loads, validates, and resolves one TOML configuration file.
    pub fn load(path: &Path) -> Result<Self> {
        let contents = fs::read_to_string(path)
            .with_context(|| format!("failed to read Agent configuration {}", path.display()))?;
        let mut config: Self = toml::from_str(contents.trim_start_matches('\u{feff}'))
            .with_context(|| format!("failed to parse Agent configuration {}", path.display()))?;

        config.normalize(path);
        config
            .validate()
            .with_context(|| format!("invalid Agent configuration {}", path.display()))?;

        Ok(config)
    }

    fn normalize(&mut self, path: &Path) {
        self.name = self.name.trim().to_owned();

        let base = path
            .parent()
            .filter(|directory| !directory.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));

        if let Some(certificate) = self.broker.ca_certificate.as_mut() {
            *certificate = resolve_path(base, certificate);
        }

        for game in &mut self.capture.games {
            game.id = game.id.trim().to_owned();

            if let Some(name) = game.name.as_mut() {
                *name = name.trim().to_owned();
            }

            if !game.executable.as_os_str().is_empty() {
                game.executable = resolve_path(base, &game.executable);
            }
        }
    }
}

/// Logging configuration.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "kebab-case", default, deny_unknown_fields)]
pub struct LogConfig {
    /// Whether logging is enabled.
    pub enabled: bool,
    /// Output destination.
    pub output: LogOutput,
    /// Minimum log level: `off`, `error`, `warn`, `info`, `debug`, or `trace`.
    #[serde(
        default = "default_log_filter",
        deserialize_with = "deserialize_log_filter"
    )]
    pub filter: LevelFilter,
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            output: LogOutput::Stdio,
            filter: LevelFilter::INFO,
        }
    }
}

/// Supported Agent log outputs.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogOutput {
    /// Write to standard error.
    #[default]
    Stdio,
    /// Write to the Windows Event Log.
    Eventlog,
}

/// Broker connection configuration.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "kebab-case", default, deny_unknown_fields)]
pub struct BrokerConfig {
    /// Broker base URL.
    pub url: Url,
    /// Optional PEM-encoded CA certificate.
    pub ca_certificate: Option<PathBuf>,
    /// Heartbeat interval in seconds.
    pub heartbeat_interval: u64,
    /// Reconnect delay in seconds.
    pub reconnect_interval: u64,
}

impl Default for BrokerConfig {
    fn default() -> Self {
        Self {
            url: Url::parse(DEFAULT_BROKER_URL).expect("default Broker URL must be valid"),
            ca_certificate: None,
            heartbeat_interval: 10,
            reconnect_interval: 5,
        }
    }
}

/// Graphics adapter selection for WGC media.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "kebab-case", default, deny_unknown_fields)]
pub struct GraphicsConfig {
    /// `auto`, `default`, or an adapter-name substring.
    #[serde(
        default = "default_graphics_adapter",
        deserialize_with = "deserialize_graphics_adapter"
    )]
    pub adapter: AdapterSelection,
}

impl Default for GraphicsConfig {
    fn default() -> Self {
        Self {
            adapter: AdapterSelection::Auto,
        }
    }
}

/// WGC capture defaults and launchable games exposed by the Agent.
#[derive(Debug, Clone, Default, Deserialize, Validate)]
#[serde(rename_all = "kebab-case", default, deny_unknown_fields)]
#[garde(custom(validate_capture_config))]
pub struct CaptureConfig {
    /// Monitor capture defaults.
    #[garde(dive)]
    pub monitor: MonitorConfig,
    /// Launchable games.
    #[garde(dive)]
    pub games: Vec<GameDefinition>,
}

/// WGC monitor capture and control defaults.
#[derive(Debug, Clone, Deserialize, Validate)]
#[serde(rename_all = "kebab-case", default, deny_unknown_fields)]
pub struct MonitorConfig {
    /// Whether this Agent exposes desktop capture as a stream target.
    #[garde(skip)]
    pub enabled: bool,
    /// Whether WGC includes the cursor.
    #[garde(skip)]
    pub cursor: bool,
    /// Whether WGC draws the capture border.
    #[garde(skip)]
    pub draw_border: bool,
    /// Output resolutions advertised to Consoles.
    #[garde(length(min = 1), inner(custom(validate_resolution)))]
    pub resolutions: Vec<VideoResolution>,
    /// Output frame rates advertised to Consoles.
    #[garde(length(min = 1), inner(range(min = 1)))]
    pub frame_rates: Vec<u32>,
    /// Whether WGC games capture Windows output loopback audio.
    #[garde(skip)]
    pub audio: bool,
    /// Optional output device name; omitted uses the Windows default.
    #[garde(skip)]
    pub audio_device: Option<String>,
    /// Whether Consoles may inject mouse and keyboard input.
    #[garde(skip)]
    pub input: bool,
}

impl Default for MonitorConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            cursor: false,
            draw_border: false,
            resolutions: Vec::new(),
            frame_rates: Vec::new(),
            audio: false,
            audio_device: None,
            input: false,
        }
    }
}

/// One advertised codec and optional exact encoder.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct VideoCodec {
    /// Codec identity.
    #[serde(rename = "codec")]
    pub id: VideoCodecId,
    /// Optional exact FFmpeg encoder name.
    #[serde(default)]
    pub encoder: Option<String>,
}

fn default_codecs() -> Vec<VideoCodec> {
    vec![
        VideoCodec {
            id: VideoCodecId::HEVC,
            encoder: None,
        },
        VideoCodec {
            id: VideoCodecId::AV1,
            encoder: None,
        },
        VideoCodec {
            id: VideoCodecId::AVC,
            encoder: None,
        },
    ]
}

fn validate_capture_config(config: &CaptureConfig, _: &()) -> garde::Result {
    if !config.monitor.enabled && config.games.is_empty() {
        return Err(garde::Error::new(
            "at least desktop capture or one game must be configured",
        ));
    }

    let mut game_ids = BTreeSet::new();
    for game in &config.games {
        if !game_ids.insert(&game.id) {
            return Err(garde::Error::new(format!(
                "game ID '{}' was configured more than once",
                game.id
            )));
        }
    }

    Ok(())
}

fn validate_resolution(resolution: &VideoResolution, _: &()) -> garde::Result {
    if resolution.width == 0 || resolution.height == 0 {
        return Err(garde::Error::new(
            "capture resolutions must have non-zero dimensions",
        ));
    }

    Ok(())
}

fn validate_codec_encoder(codec: &VideoCodec, _: &()) -> garde::Result {
    if let Some(encoder) = codec.encoder.as_deref()
        && !codec.id.supported_encoder_names().contains(&encoder)
    {
        return Err(garde::Error::new(format!(
            "unsupported encoder '{encoder}' for {:?}",
            codec.id
        )));
    }

    Ok(())
}

fn default_log_filter() -> LevelFilter {
    LevelFilter::INFO
}

fn deserialize_log_filter<'de, D>(deserializer: D) -> Result<LevelFilter, D::Error>
where
    D: Deserializer<'de>,
{
    let value = String::deserialize(deserializer)?;

    LevelFilter::from_str(&value).map_err(de::Error::custom)
}

fn default_graphics_adapter() -> AdapterSelection {
    AdapterSelection::Auto
}

fn deserialize_graphics_adapter<'de, D>(deserializer: D) -> Result<AdapterSelection, D::Error>
where
    D: Deserializer<'de>,
{
    let value = String::deserialize(deserializer)?;

    AdapterSelection::from_str(&value).map_err(de::Error::custom)
}

fn resolve_path(base: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_owned()
    } else {
        base.join(path)
    }
}
