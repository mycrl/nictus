use std::path::Path;

use anyhow::Result;
use nictus_gateway::{GatewayConnection, console::ConsoleClient};
use url::Url;

/// Connects a native console to the broker's tonic gRPC endpoint.
pub async fn connect(broker_url: &Url, ca_certificate: Option<&Path>) -> Result<ConsoleClient> {
    let connection = GatewayConnection::connect(broker_url.as_str(), ca_certificate).await?;

    Ok(ConsoleClient::new(&connection))
}
