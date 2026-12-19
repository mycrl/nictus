mod service;

use std::{fs, net::SocketAddr, path::PathBuf, time::Duration};

use anyhow::{Context, Result, bail};
use clap::Parser;
use nictus_gateway::{
    RTCIceServer,
    broker::{GatewayBroker, GatewayTls},
};
use tracing_subscriber::EnvFilter;

use crate::service::Service;

#[derive(Debug, Parser)]
#[command(name = "broker", version, about = "Nictus tonic gRPC gateway broker")]
struct Args {
    /// Listen address for the Agent and Console gRPC endpoints.
    #[arg(long, default_value = "127.0.0.1:8080")]
    bind: SocketAddr,

    /// ICE servers as a JSON array shared by agents and consoles.
    #[arg(long, default_value = "[]", value_name = "JSON")]
    ice_servers: String,

    /// PEM-encoded TLS certificate chain. Enables TLS when supplied together
    /// with --tls-key.
    #[arg(long, requires = "tls_key", value_name = "PEM")]
    tls_cert: Option<PathBuf>,

    /// PEM-encoded TLS private key. Enables TLS when supplied together with
    /// --tls-cert.
    #[arg(long, requires = "tls_cert", value_name = "PEM")]
    tls_key: Option<PathBuf>,

    /// Tracing filter.
    #[arg(long, default_value = "broker=info")]
    log_filter: String,

    /// Seconds before an inactive agent leaves discovery.
    #[arg(long, default_value_t = 35, value_parser = clap::value_parser!(u64).range(1..))]
    agent_timeout: u64,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let ice_servers: Vec<RTCIceServer> =
        serde_json::from_str(&args.ice_servers).unwrap_or_else(|error| {
            eprintln!("invalid --ice-servers JSON: {error}");

            std::process::exit(2);
        });

    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::new(args.log_filter))
        .init();

    let tls = match (args.tls_cert, args.tls_key) {
        (Some(certificate), Some(key)) => Some(GatewayTls {
            certificate: fs::read(&certificate)
                .with_context(|| format!("failed to read {}", certificate.display()))?,
            private_key: fs::read(&key)
                .with_context(|| format!("failed to read {}", key.display()))?,
        }),
        (None, None) => None,
        _ => bail!("--tls-cert and --tls-key must be supplied together"),
    };
    let gateway = GatewayBroker::new(Service::new(
        ice_servers,
        Duration::from_secs(args.agent_timeout),
    ));

    let scheme = if tls.is_some() { "https" } else { "http" };
    tracing::info!("Nictus Broker listening on {scheme}://{}", args.bind);
    gateway.serve(args.bind, tls).await
}
