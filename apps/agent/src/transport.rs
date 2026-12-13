//! Agent-owned WebSocket transport.

use std::{
    fs::File,
    io::{self, BufReader},
    path::Path,
    sync::Arc,
};

use anyhow::{Context as AnyhowContext, Result, bail};
use futures_util::{SinkExt, StreamExt};
use nictus_gateway::{Transport, async_trait};
use rustls::{ClientConfig, RootCertStore};
use tokio::sync::{
    Mutex,
    mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
};

use tokio_tungstenite::{Connector, connect_async_tls_with_config, tungstenite::Message};

pub(crate) async fn connect(
    url: &str,
    ca_certificate: Option<&Path>,
) -> Result<WebSocketTransport> {
    let (socket, _) = connect_async_tls_with_config(
        url,
        None,
        false,
        ca_certificate.map(create_tls_connector).transpose()?,
    )
    .await
    .with_context(|| format!("failed to connect to {url}"))?;

    let (mut sender, mut receiver) = socket.split();
    let (input, input_receiver) = unbounded_channel();
    let (output, mut output_receiver) = unbounded_channel::<Vec<u8>>();

    tokio::spawn(async move {
        while let Some(message) = receiver.next().await {
            let Ok(Message::Binary(bytes)) = message else {
                continue;
            };

            if bytes.is_empty() {
                continue;
            }

            if input.send(TransportInput::Data(bytes.to_vec())).is_err() {
                return;
            }
        }

        let _ = input.send(TransportInput::Close);
    });

    tokio::spawn(async move {
        while let Some(bytes) = output_receiver.recv().await {
            if sender.send(Message::Binary(bytes.into())).await.is_err() {
                return;
            }
        }
    });

    Ok(WebSocketTransport {
        input: Mutex::new(input_receiver),
        output,
    })
}

fn create_tls_connector(path: &Path) -> Result<Connector> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());

    let file = File::open(path)
        .with_context(|| format!("failed to open CA certificate {}", path.display()))?;

    let mut reader = BufReader::new(file);
    let certificates = rustls_pemfile::certs(&mut reader)
        .collect::<std::result::Result<Vec<_>, _>>()
        .with_context(|| format!("failed to parse CA certificate {}", path.display()))?;

    if certificates.is_empty() {
        bail!("CA certificate {} contains no certificates", path.display());
    }

    for certificate in certificates {
        roots
            .add(certificate)
            .with_context(|| format!("invalid CA certificate {}", path.display()))?;
    }

    let config = ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();

    Ok(Connector::Rustls(Arc::new(config)))
}

pub(crate) struct WebSocketTransport {
    input: Mutex<UnboundedReceiver<TransportInput>>,
    output: UnboundedSender<Vec<u8>>,
}

enum TransportInput {
    Data(Vec<u8>),
    Close,
}

#[async_trait]
impl Transport for WebSocketTransport {
    async fn receive(&self) -> io::Result<Option<Vec<u8>>> {
        let mut input = self.input.lock().await;

        match input.recv().await {
            Some(TransportInput::Data(data)) => Ok(Some(data)),
            Some(TransportInput::Close) | None => Ok(None),
        }
    }

    async fn send(&self, data: Vec<u8>) -> io::Result<()> {
        self.output
            .send(data)
            .map_err(|_| io::Error::other("WebSocket writer closed"))
    }
}
