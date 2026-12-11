use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result, bail};
use gateway::VideoCodec;
use nictus_core::{
    AdapterSelection,
    adapter::VideoCodecCatalog,
    codec::{VideoCodec as VideoCodecImplementation, VideoCodecId, VideoCodecType},
    hal::Graphics as CoreGraphics,
    streamer::VideoResolution,
};

use serde::Deserialize;
use url::Url;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Broker {
    /// Broker base URL, for example `http://127.0.0.1:8080`.
    pub address: String,
    /// Optional PEM-encoded CA certificate used to verify the broker.
    ///
    /// Public roots are always trusted. Configure this field when the broker
    /// uses a certificate issued by a private CA. The path is resolved from the
    /// agent process working directory.
    pub ca_certificate: Option<PathBuf>,
    /// Name shown to consoles.
    pub name: String,
    /// Heartbeat interval in seconds.
    #[serde(default = "Broker::default_heartbeat")]
    pub heartbeat_seconds: u64,
    /// Reconnect delay after the gateway connection fails.
    #[serde(default = "Broker::default_reconnect")]
    pub reconnect_seconds: u64,
}

impl Broker {
    /// Converts the broker base URL into the agent gateway WebSocket URL.
    pub fn websocket_url(&self) -> Result<String> {
        let mut url = Url::parse(self.address.trim())
            .context("broker.address must be a valid HTTP or HTTPS URL")?;
        let scheme = match url.scheme() {
            "http" => "ws",
            "https" => "wss",
            value => bail!("broker.address must use http or https, not {value}"),
        };

        url.set_scheme(scheme)
            .map_err(|_| anyhow::anyhow!("failed to derive WebSocket scheme"))?;
        url.set_path("/api/agent/stream");
        url.set_query(None);
        url.set_fragment(None);

        Ok(url.to_string())
    }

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
    /// Whether visible relative pointer movement is confined to the captured
    /// display.
    #[serde(default = "Input::default_confine_cursor")]
    pub confine_cursor: bool,
    /// Whether the browser may periodically correct the visible host cursor
    /// position.
    #[serde(default = "Input::default_sync_cursor_position")]
    pub sync_cursor_position: bool,
}

impl Input {
    fn default_enable() -> bool {
        true
    }

    fn default_confine_cursor() -> bool {
        true
    }

    fn default_sync_cursor_position() -> bool {
        true
    }
}

impl Default for Input {
    fn default() -> Self {
        Self {
            enabled: Self::default_enable(),
            confine_cursor: Self::default_confine_cursor(),
            sync_cursor_position: Self::default_sync_cursor_position(),
        }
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
    /// Exact encoder implementation names selected per codec.
    #[serde(default)]
    pub encoders: Encoders,
}

impl Streaming {
    /// Returns whether `codec` may be advertised and selected.
    pub fn codec_enabled(&self, codec: VideoCodec) -> bool {
        self.codecs.contains(&codec)
    }

    /// Resolves the configured encoder for one codec.
    pub fn encoder(
        &self,
        codec: VideoCodec,
        graphics: &Arc<CoreGraphics>,
    ) -> Result<Option<VideoCodecImplementation>> {
        if !self.codec_enabled(codec) {
            bail!("codec {codec:?} is disabled in streaming.codecs");
        }

        let Some(name) = self.encoder_name(codec) else {
            return Ok(None);
        };

        let codec_id = Self::codec_id(codec);
        VideoCodecCatalog::encoder_implementations(codec_id, graphics)
            .into_iter()
            .find(|implementation| {
                implementation.ty() == VideoCodecType::Encoder(codec_id)
                    && implementation.codec_name() == name
            })
            .map(Some)
            .ok_or_else(|| anyhow::anyhow!("unsupported encoder `{name}` for {codec:?}"))
    }

    pub(crate) fn validate(&self, graphics: &Arc<CoreGraphics>) -> Result<()> {
        if self.codecs.is_empty() {
            bail!("streaming.codecs must not be empty");
        }

        for codec in &self.codecs {
            let id = Self::codec_id(*codec);
            let implementations = VideoCodecCatalog::encoder_implementations(id, graphics);
            if implementations.is_empty() {
                bail!("streaming.codecs contains unavailable codec {codec:?}");
            }

            if let Some(name) = self.encoder_name(*codec)
                && !implementations.iter().any(|implementation| {
                    implementation.ty() == VideoCodecType::Encoder(id)
                        && implementation.codec_name() == name
                })
            {
                let supported = implementations
                    .iter()
                    .map(|implementation| implementation.codec_name())
                    .collect::<Vec<_>>()
                    .join(", ");

                bail!(
                    "unsupported encoder `{name}` for {codec:?}; available encoders: {supported}"
                );
            }
        }

        for codec in [VideoCodec::H264, VideoCodec::Hevc, VideoCodec::Av1] {
            if self.encoder_name(codec).is_some() && !self.codec_enabled(codec) {
                bail!("streaming.encoders configures disabled codec {codec:?}");
            }
        }

        Ok(())
    }

    fn encoder_name(&self, codec: VideoCodec) -> Option<&str> {
        match codec {
            VideoCodec::H264 => self.encoders.h264.as_deref(),
            VideoCodec::Hevc => self.encoders.hevc.as_deref(),
            VideoCodec::Av1 => self.encoders.av1.as_deref(),
        }
    }

    fn codec_id(codec: VideoCodec) -> VideoCodecId {
        match codec {
            VideoCodec::H264 => VideoCodecId::AVC,
            VideoCodec::Hevc => VideoCodecId::HEVC,
            VideoCodec::Av1 => VideoCodecId::AV1,
        }
    }

    fn default_ice_candidate_pool_size() -> u8 {
        4
    }

    fn default_codecs() -> Vec<VideoCodec> {
        vec![VideoCodec::H264, VideoCodec::Hevc, VideoCodec::Av1]
    }
}

impl Default for Streaming {
    fn default() -> Self {
        Self {
            ice_candidate_pool_size: Self::default_ice_candidate_pool_size(),
            codecs: Self::default_codecs(),
            encoders: Encoders::default(),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Encoders {
    /// Exact FFmpeg encoder name for H.264.
    pub h264: Option<String>,
    /// Exact FFmpeg encoder name for HEVC.
    pub hevc: Option<String>,
    /// Exact FFmpeg encoder name for AV1.
    pub av1: Option<String>,
}

/// Agent runtime configuration.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Config {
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
        let config: Self = toml::from_str(&fs::read_to_string(path.as_ref())?)?;

        {
            if config.broker.name.trim().is_empty() {
                bail!("broker.name must not be empty");
            }

            let websocket_url = config.broker.websocket_url()?;

            if config.broker.ca_certificate.is_some() && !websocket_url.starts_with("wss://") {
                bail!("broker.ca-certificate requires an https broker.address");
            }

            if let Some(path) = &config.broker.ca_certificate
                && !path.is_file()
            {
                bail!(
                    "broker.ca-certificate does not exist or is not a file: {}",
                    path.display()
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
        }

        Ok(config.into())
    }
}
