//! Shared tonic channel ownership for broker clients.

use std::{fs, path::Path, time::Duration};

use anyhow::{Context, Result, bail};
use tonic::transport::{Certificate, Channel, ClientTlsConfig, Endpoint};

/// One HTTP/2 gRPC channel connected to a Nictus Broker.
///
/// Cloning this value clones the underlying tonic channel. The connection is
/// released when the last client and clone are dropped.
#[derive(Clone)]
pub struct GatewayConnection {
    channel: Channel,
}

impl GatewayConnection {
    /// Connects to a Broker endpoint such as `http://127.0.0.1:8080`.
    ///
    /// HTTPS endpoints trust the web PKI roots. When `ca_certificate` is
    /// supplied, its PEM certificates are added to that trust set.
    pub async fn connect(endpoint: &str, ca_certificate: Option<&Path>) -> Result<Self> {
        let endpoint_uri = endpoint.to_owned();
        let mut endpoint = Endpoint::from_shared(endpoint.to_owned())
            .with_context(|| format!("invalid broker endpoint {endpoint}"))?;

        match endpoint.uri().scheme_str() {
            Some("http") => {}
            Some("https") => {
                let mut tls = ClientTlsConfig::new().with_webpki_roots();

                if let Some(path) = ca_certificate {
                    let pem = fs::read(path)
                        .with_context(|| format!("failed to read {}", path.display()))?;
                    tls = tls.ca_certificate(Certificate::from_pem(pem));
                }

                endpoint = endpoint
                    .tls_config(tls)
                    .context("failed to configure broker TLS")?;
            }
            Some(scheme) => bail!("broker endpoint must use http or https, not {scheme}"),
            None => bail!("broker endpoint must include a scheme"),
        }

        let channel = endpoint
            .connect_timeout(Duration::from_secs(5))
            .tcp_nodelay(true)
            .connect()
            .await
            .with_context(|| format!("failed to connect to {endpoint_uri}"))?;

        Ok(Self { channel })
    }

    /// Creates a connection from an already configured tonic channel.
    pub fn from_channel(channel: Channel) -> Self {
        Self { channel }
    }

    /// Returns the shared tonic channel.
    pub fn channel(&self) -> Channel {
        self.channel.clone()
    }
}
