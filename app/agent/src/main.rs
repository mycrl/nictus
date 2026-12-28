//! Nictus Agent executable.
//!
//! The process loads its JSON configuration, initializes logging and Core, then
//! maintains one Gateway connection to the Broker. `Service` registers the
//! configured monitor and game sources, serves session requests, and owns each
//! media session until the Console closes it or the transport fails.

mod configure;
mod service;

use anyhow::{Result, anyhow};
use clap::Parser;
use tracing::level_filters::LevelFilter;
use tracing_subscriber::{Layer, filter::Targets, layer::SubscriberExt, util::SubscriberInitExt};

use crate::{
    configure::{Config, LogTarget},
    service::Service,
};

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

#[derive(Debug, Parser)]
struct Args {
    /// Path to the JSON Agent configuration file.
    #[clap(long, default_value = "./agent.json")]
    config: String,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let config = Config::load(&args.config).await?;

    if config.log.enabled {
        let filter = Targets::new()
            .with_default(config.log.level)
            .with_target("protorpc", config.log.level.min(LevelFilter::WARN));

        match config.log.target {
            LogTarget::Stdio => tracing_subscriber::registry()
                .with(
                    tracing_subscriber::fmt::layer()
                        .with_ansi(true)
                        .with_writer(std::io::stderr)
                        .with_filter(filter),
                )
                .init(),
            LogTarget::Eventlog => tracing_subscriber::registry()
                .with(
                    tracing_layer_win_eventlog::EventLogLayer::new(&format!(
                        "NictusAgent-{}",
                        config.name
                    ))?
                    .with_filter(filter),
                )
                .init(),
        }
    }

    if !nictus_core::initialize() {
        return Err(anyhow!("failed to initialize core"));
    }

    tracing::info!(
        agent = %config.name,
        config = %args.config,
        "Nictus agent starting"
    );

    Service::new(config)?.run().await
}
