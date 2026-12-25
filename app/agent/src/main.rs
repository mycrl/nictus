mod broker;
mod config;
mod game;
mod session;

use anyhow::Result;
use tracing_subscriber::{Layer, layer::SubscriberExt, util::SubscriberInitExt};

use crate::{
    broker::BrokerService,
    config::{Config, ConfigCommand, LogOutput},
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

#[tokio::main]
async fn main() -> Result<()> {
    let command = ConfigCommand::parse();
    let config = Config::load(&command.path)?;

    if config.log.enabled {
        match config.log.output {
            LogOutput::Stdio => tracing_subscriber::registry()
                .with(
                    tracing_subscriber::fmt::layer()
                        .with_ansi(true)
                        .with_writer(std::io::stderr)
                        .with_filter(config.log.filter),
                )
                .init(),
            LogOutput::Eventlog => tracing_subscriber::registry()
                .with(tracing_layer_win_eventlog::EventLogLayer::new(&format!(
                    "NictusAgent-{}",
                    config.name
                ))?)
                .init(),
        }
    }

    tracing::info!(
        agent = %config.name,
        config = %command.path.display(),
        "Nictus agent starting"
    );

    let result = BrokerService::run(config).await;

    nictus_core::shutdown();

    result
}
