//! JSON configuration model for the Agent executable.
//!
//! Most fields use Serde's standard representation. Codec identifiers, encoder
//! names, display resolutions, and the graphics adapter are stored as strings
//! in the JSON file and converted through their core `FromStr`
//! implementations, which keeps the configuration readable and accepts the
//! same names shown by the SDK.

use std::{fmt::Display, path::PathBuf, str::FromStr};

use anyhow::Result;
use serde::{Deserialize, Deserializer, de};
use tracing::level_filters::LevelFilter;
use url::Url;
use uuid::Uuid;

use nictus_core::{
    AdapterSelection,
    codec::{VideoCodecId, VideoEncoderName},
    session::VideoResolution,
};

/// Video and network choices advertised for one capture source.
///
/// The Broker exposes these lists to the Console and rejects session requests
/// outside them. The values are source-specific; encoder implementations are
/// configured globally in [`Config::codecs`].
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    /// Supported video codecs, parsed from names such as `"av1"`.
    #[serde(default, deserialize_with = "Config::deserialize_items")]
    pub codecs: Vec<VideoCodecId>,
    /// Supported output sizes, parsed from strings such as `"1920x1080"`.
    #[serde(default, deserialize_with = "Config::deserialize_items")]
    pub resolutions: Vec<VideoResolution>,
    /// Supported target frame rates in frames per second.
    #[serde(default)]
    pub frame_rates: Vec<u32>,
    /// Supported target video bitrates in kilobits per second.
    #[serde(default)]
    pub bitrate_kbps: Vec<u32>,
}

/// Destination used by the tracing subscriber.
#[derive(Default, Debug, Copy, Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogTarget {
    /// Write logs to standard error, which is suitable for foreground runs.
    #[default]
    Stdio,
    /// Write logs to the Windows Application event log.
    Eventlog,
}

/// Logging settings loaded from the `log` section.
#[derive(Debug, Clone, Deserialize)]
pub struct Log {
    /// Whether tracing output is enabled. Logging is disabled by default.
    #[serde(default)]
    pub enabled: bool,
    /// Where enabled log records are written.
    #[serde(default)]
    pub target: LogTarget,
    /// Maximum enabled tracing level.
    #[serde(
        default = "Log::default_level",
        deserialize_with = "Config::deserialize"
    )]
    pub level: LevelFilter,
}

impl Log {
    fn default_level() -> LevelFilter {
        LevelFilter::INFO
    }
}

impl Default for Log {
    fn default() -> Self {
        Self {
            enabled: false,
            target: LogTarget::Stdio,
            level: Self::default_level(),
        }
    }
}

/// Broker connection settings.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Broker {
    /// Broker base URL. The Agent derives the `/api/agent/stream` WebSocket
    /// endpoint and maps `http`/`https` to `ws`/`wss` when connecting.
    #[serde(default = "Broker::default_url")]
    pub url: Url,
    /// Optional PEM certificate added to the trust store for a private CA.
    pub ca_certificate: Option<PathBuf>,
}

impl Broker {
    fn default_url() -> Url {
        Url::parse("http://localhost:8080").unwrap()
    }
}

impl Default for Broker {
    fn default() -> Self {
        Self {
            url: Self::default_url(),
            ca_certificate: None,
        }
    }
}

/// Configuration for one captureable display.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Monitor {
    /// Stable within one process lifetime. The value is generated when the
    /// configuration is deserialized because source identifiers are not read
    /// from the JSON file.
    #[serde(skip, default = "Source::default_id")]
    pub id: String,
    /// Optional display selector matched against the Windows GDI device name
    /// when a session is opened. When absent, the current primary display is
    /// captured.
    pub name: Option<String>,
    /// Whether the capture includes the host cursor.
    #[serde(default)]
    pub cursor: bool,
    /// Whether a border is drawn around the captured display.
    #[serde(default)]
    pub draw_border: bool,
    /// Whether the session advertises and captures the default audio output.
    #[serde(default)]
    pub audio: bool,
    /// Whether the session enables remote keyboard and mouse input.
    #[serde(default)]
    pub input: bool,
    /// Choices offered by the Broker and Console for this display.
    pub capabilities: Capabilities,
}

/// Configuration for one launchable game source.
#[derive(Debug, Clone, Deserialize)]
pub struct Game {
    /// Stable within one process lifetime. Like [`Monitor::id`], it is
    /// generated at deserialization time.
    #[serde(skip, default = "Source::default_id")]
    pub id: String,
    /// Display name shown by the Console.
    pub name: String,
    /// Executable started when a Console opens a session for this game.
    pub executable: PathBuf,
    /// Arguments passed to the executable.
    pub arguments: Vec<String>,
    /// Whether the child-owned media session enables audio.
    #[serde(default)]
    pub audio: bool,
    /// Choices offered by the Broker and Console for this game.
    pub capabilities: Capabilities,
}

/// A capture source registered by the Agent.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Source {
    /// A display captured directly by the Agent through WGC.
    Monitor(Monitor),
    /// A game whose own bridge process owns capture and media encoding.
    Game(Game),
}

impl Source {
    fn default_id() -> String {
        Uuid::new_v4().to_string()
    }
}

/// Global video codec and encoder selection.
#[derive(Debug, Clone, Deserialize)]
pub struct Codec {
    /// Codec identifier advertised by the sources.
    #[serde(rename = "codec", deserialize_with = "Config::deserialize")]
    pub id: VideoCodecId,
    /// Exact encoder implementation used for this codec.
    #[serde(deserialize_with = "Config::deserialize")]
    pub encoder: VideoEncoderName,
}

/// Graphics runtime selection shared by all Agent-owned sessions.
#[derive(Default, Debug, Clone, Deserialize)]
pub struct Graphics {
    /// DXGI adapter selector. The default lets the core choose automatically.
    #[serde(
        default = "Graphics::default_adapter",
        deserialize_with = "Config::deserialize"
    )]
    pub adapter: AdapterSelection,
}

impl Graphics {
    fn default_adapter() -> AdapterSelection {
        AdapterSelection::Auto
    }
}

/// Complete Agent runtime configuration.
#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    /// Agent identifier sent to the Broker during registration.
    pub id: String,
    /// Human-readable Agent name shown by the Console.
    pub name: String,
    /// Logging configuration.
    #[serde(default)]
    pub log: Log,
    /// Broker connection and TLS settings.
    #[serde(default)]
    pub broker: Broker,
    /// Graphics adapter selection.
    #[serde(default)]
    pub graphics: Graphics,
    /// Monitors and games exposed by this Agent.
    pub sources: Vec<Source>,
    /// Codec implementations available to every source.
    pub codecs: Vec<Codec>,
}

impl Config {
    fn deserialize<'de, D, T>(deserializer: D) -> Result<T, D::Error>
    where
        D: Deserializer<'de>,
        T: FromStr,
        T::Err: Display,
    {
        T::from_str(&String::deserialize(deserializer)?).map_err(de::Error::custom)
    }

    fn deserialize_items<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
    where
        D: Deserializer<'de>,
        T: FromStr,
        T::Err: Display,
    {
        Vec::<String>::deserialize(deserializer)?
            .into_iter()
            .map(|item| T::from_str(&item).map_err(de::Error::custom))
            .collect::<Result<Vec<T>, _>>()
    }

    /// Reads and deserializes one UTF-8 JSON configuration file.
    ///
    /// This only checks JSON syntax and field-level deserialization. It does not
    /// validate cross-field constraints such as unique source identifiers,
    /// executable paths, or non-empty capability lists.
    pub async fn load(path: &str) -> Result<Self> {
        Ok(serde_json::from_str(
            tokio::fs::read_to_string(path).await?.as_str(),
        )?)
    }
}
