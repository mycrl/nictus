mod broker;
mod monitor;
mod session;

use std::{path::PathBuf, str::FromStr, sync::Arc};

use anyhow::{Result, bail};
use clap::{ArgAction, Parser, builder::PossibleValuesParser};
use nictus_core::{AdapterSelection, Nictus, codec::VideoCodecId, streamer::VideoResolution};
use tracing::level_filters::LevelFilter;
use tracing_subscriber::{Layer, layer::SubscriberExt, util::SubscriberInitExt};
use url::Url;

use crate::broker::BrokerService;

/// Requests the high-performance NVIDIA GPU through the NVIDIA Optimus driver
/// convention. The driver reads this exported data symbol from the executable.
/// A low bit of `1` expresses the preference; it does not force an explicit
/// DXGI adapter selection.
#[unsafe(no_mangle)]
#[used]
pub static NvOptimusEnablement: u32 = 1;

/// Requests the high-performance AMD GPU through the AMD PowerXpress driver
/// convention. The driver reads this exported data symbol from the executable.
/// A value of `1` expresses the preference; it does not override an adapter
/// selected explicitly by the application or the user.
#[unsafe(no_mangle)]
#[used]
pub static AmdPowerXpressRequestHighPerformance: u32 = 1;

#[derive(Debug, Clone)]
pub struct VideoCodec {
    pub id: VideoCodecId,
    pub encoder: Option<String>,
}

#[derive(Debug, Parser, Clone)]
#[command(
    name = "agent-worker",
    version,
    about = "Nictus headless streaming agent"
)]
pub struct Args {
    /// Name shown to consoles.
    #[arg(long)]
    pub name: String,
    /// Enable log output.
    #[arg(long, default_value_t = true)]
    pub log: bool,
    /// Logs can be output via two methods: stdio and Windows Event Log.
    ///
    /// example: stdio/eventlog
    #[arg(
        long, 
        default_value = "stdio", 
        value_parser = PossibleValuesParser::new(["stdio", "eventlog"])
    )]
    pub log_output: String,
    #[arg(
        long, 
        default_value = "info", 
        value_parser = |value: &str| LevelFilter::from_str(value)
    )]
    pub log_filter: LevelFilter,
    /// Broker base URL, for example `http://127.0.0.1:8080`.
    #[arg(
        long,
        default_value = "http://localhost:8080", 
        value_parser = |value: &str| Url::parse(value)
    )]
    pub broker_url: Url,
    /// Optional PEM-encoded CA certificate used to verify the broker.
    ///
    /// Public roots are always trusted. Configure this field when the broker
    /// uses a certificate issued by a private CA. The path is resolved from the
    /// agent process working directory.
    #[arg(long)]
    pub broker_ca_certificate: Option<PathBuf>,
    /// Heartbeat interval in seconds.
    #[arg(long, default_value_t = 10)]
    pub broker_heartbeat_interval: u64,
    /// Reconnect delay after the gateway connection fails.
    #[arg(long, default_value_t = 5)]
    pub broker_reconnect_interval: u64,
    /// `auto`, `default`, or a case-insensitive adapter name substring.
    ///
    /// `auto` probes hardware adapters and prefers the adapter with the best
    /// usable video encoder support. `default` uses the Windows default D3D11
    /// device. Any other value matches the DXGI adapter description.
    #[arg(
        long, 
        default_value = "auto", 
        value_parser = |value: &str| AdapterSelection::from_str(value)
    )]
    pub graphics_adapter: AdapterSelection,
    /// Monitor device name or friendly name used for streaming and snapshots.
    ///
    /// `None` uses the primary display. A configured display that is no longer
    /// available falls back to the primary display or the first active display.
    #[arg(long)]
    pub capture_monitor: Option<String>,
    /// Whether Windows Graphics Capture includes the cursor.
    #[arg(long, default_value_t = false, action = ArgAction::Set)]
    pub capture_cursor: bool,
    /// Whether Windows Graphics Capture draws its capture border.
    #[arg(long, default_value_t = false, action = ArgAction::Set)]
    pub capture_draw_border: bool,
    /// Output resolutions advertised to consoles.
    ///
    /// example: 1920x1080,680x460
    #[arg(
        long, 
        value_delimiter = ',', 
        value_parser = |value: &str| VideoResolution::from_str(value)
    )]
    pub capture_resolutions: Vec<VideoResolution>,
    /// Output frame rates advertised to consoles.
    #[arg(long, value_delimiter = ',')]
    pub capture_frame_rates: Vec<u32>,
    /// Enable WASAPI output-loopback capture.
    #[arg(long, default_value_t = false, action = ArgAction::Set)]
    pub audio: bool,
    /// Output device name used for loopback capture.
    ///
    /// `None` uses the Windows default output device. A configured device that
    /// is no longer available also falls back to the default.
    #[arg(long)]
    pub audio_device: Option<String>,
    /// Whether the console may inject mouse and keyboard events.
    #[arg(long, default_value_t = false, action = ArgAction::Set)]
    pub input: bool,
    /// Number of candidates gathered before the offer is sent.
    #[arg(long, default_value_t = 4)]
    pub stream_ice_candidate_pool_size: u8,
    /// Video codecs advertised to consoles.
    ///
    /// example: hevc=hevc_nvenc,av1=av1_nvenc,avc
    #[arg(
        long, 
        default_value = "hevc,av1,avc", 
        value_delimiter = ',', 
        value_parser = |value: &str| {
            let (id, encoder) = match value.split_once('=') {
                Some((id, encoder)) => (id, Some(encoder)),
                None => (value, None),
            };

            let id = id
                .parse::<VideoCodecId>()
                .map_err(|error| format!("Invalid video codec: {error}"))?;
            
            let encoder = encoder.map(str::to_owned);
            if let Some(ref codec) = encoder {
                if !id.supported_encoder_names().contains(&codec.as_str()) {
                    return Err(format!("Unsupported the video codec: {codec}"));
                }
            }

            Ok(VideoCodec { id, encoder })
        }
    )]
    pub stream_codecs: Vec<VideoCodec>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();

    if args.log {
        if args.log_output == "stdio" {
            tracing_subscriber::registry()
                .with(
                    tracing_subscriber::fmt::layer()
                        .with_ansi(true)
                        .with_writer(std::io::stderr)
                        .with_filter(args.log_filter),
                )
                .init();
        } else {
            tracing_subscriber::registry()
                .with(tracing_layer_win_eventlog::EventLogLayer::new(&format!(
                    "NictusAgent-{}",
                    args.name
                ))?)
                .init();
        }
    }

    tracing::info!(%args.name, "Nictus agent starting");

    if !nictus_core::initialize() {
        bail!("failed to initialize the Nictus SDK");
    }

    let nictus = Arc::new(Nictus::new_with_adapter_selection(
        args.graphics_adapter.clone(),
    )?);

    let result = BrokerService::run(args, nictus).await;

    nictus_core::shutdown();

    result
}
