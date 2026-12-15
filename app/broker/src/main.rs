mod service;
mod socket;
mod transport;

use std::{net::SocketAddr, path::PathBuf, time::Duration};

use anyhow::{Context, Result, bail};
use axum::{Router, routing::get_service};

use axum_server::{Handle, tls_rustls::RustlsConfig};
use clap::Parser;
use nictus_gateway::RTCIceServer;
use tokio::net::TcpListener;
use tower_http::services::{ServeDir, ServeFile};
use tracing_subscriber::EnvFilter;

use crate::{service::Service, transport::GatewayBroker};

#[derive(Debug, Parser)]
#[command(
    name = "broker",
    version,
    about = "Nictus HTTP, WebSocket, and gateway broker"
)]
struct Args {
    /// HTTP listen address.
    #[arg(long, default_value = "127.0.0.1:8080")]
    bind: SocketAddr,

    /// Directory containing the built console client.
    #[arg(long)]
    console_dir: PathBuf,

    /// ICE servers as a JSON array shared by agents and consoles.
    #[arg(long, default_value = "[]", value_name = "JSON")]
    ice_servers: String,

    /// PEM-encoded TLS certificate chain. Enables HTTPS and WSS when supplied
    /// together with --tls-key.
    #[arg(long, requires = "tls_key", value_name = "PEM")]
    tls_cert: Option<PathBuf>,

    /// PEM-encoded TLS private key. Enables HTTPS and WSS when supplied
    /// together with --tls-cert.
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

    let gateway = GatewayBroker::new(Service::new(
        ice_servers,
        Duration::from_secs(args.agent_timeout),
    ));

    let index_service = ServeFile::new(args.console_dir.join("index.html"));
    let app = Router::new()
        .nest("/api", gateway.create_router())
        .route("/", get_service(index_service.clone()))
        .route("/stream/{*session}", get_service(index_service))
        .nest_service("/assets", ServeDir::new(args.console_dir.join("assets")));

    let server = BrokerServer::new(
        args.bind,
        app,
        match (args.tls_cert, args.tls_key) {
            (Some(certificate), Some(key)) => Some(TlsFiles { certificate, key }),
            (None, None) => None,
            _ => bail!("--tls-cert and --tls-key must be supplied together"),
        },
    );

    tokio::select! {
        result = server.run() => result,
        result = gateway.run() => result,
    }
}

struct BrokerServer {
    bind: SocketAddr,
    app: Router,
    tls: Option<TlsFiles>,
}

impl BrokerServer {
    fn new(bind: SocketAddr, app: Router, tls: Option<TlsFiles>) -> Self {
        Self { bind, app, tls }
    }

    async fn run(self) -> Result<()> {
        if let Some(tls) = self.tls {
            let config = RustlsConfig::from_pem_file(&tls.certificate, &tls.key)
                .await
                .with_context(|| {
                    format!(
                        "failed to load TLS certificate {} and key {}",
                        tls.certificate.display(),
                        tls.key.display()
                    )
                })?;

            tracing::info!("Nictus HTTPS server listening on https://{}", self.bind);

            let handle = Handle::new();
            tokio::spawn(shutdown_server(handle.clone()));

            axum_server::bind_rustls(self.bind, config)
                .handle(handle)
                .serve(self.app.into_make_service())
                .await?;

            return Ok(());
        }

        let listener = TcpListener::bind(self.bind).await?;

        tracing::info!("Nictus HTTP server listening on http://{}", self.bind);

        axum::serve(listener, self.app)
            .with_graceful_shutdown(shutdown_signal())
            .await?;

        Ok(())
    }
}

struct TlsFiles {
    certificate: PathBuf,
    key: PathBuf,
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}

async fn shutdown_server(handle: Handle<SocketAddr>) {
    shutdown_signal().await;
    handle.graceful_shutdown(Some(Duration::from_secs(10)));
}
