//! WebSocket transport used between the Agent and the Broker.
//!
//! Gateway sees this type only through [`Transport`]: one binary WebSocket
//! message is one contiguous Gateway input or output item. Ping and Pong
//! control frames are handled inside the transport and never enter the Gateway
//! byte stream.

use std::{fs::File, io::BufReader, sync::Arc, time::Duration};

use anyhow::{Result, anyhow};
use futures_util::{SinkExt, StreamExt};
use nictus_gateway::{Transport, async_trait};
use rustls::{ClientConfig, RootCertStore};
use tokio::sync::{
    Mutex,
    mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
};

use tokio_tungstenite::{Connector, connect_async_tls_with_config, tungstenite::Message};
use webpki_roots::TLS_SERVER_ROOTS;

use crate::configure::Config;

/// Connected WebSocket transport split into reader and writer tasks.
///
/// Incoming non-empty binary frames are queued in `input`. Calls to
/// [`Transport::send`] queue bytes in `output`; a separate task writes them in
/// call order and also emits periodic WebSocket Ping frames.
pub struct Socket {
    /// Serializes calls to [`Transport::receive`] so only one Gateway reader
    /// can consume the next binary frame at a time.
    input: Mutex<UnboundedReceiver<Vec<u8>>>,
    /// Turns Gateway output items into messages for the WebSocket writer task.
    output: UnboundedSender<Vec<u8>>,
}

impl Socket {
    /// Connects to the Agent endpoint on the configured Broker.
    ///
    /// The configured `http`/`https` base URL is converted to `ws`/`wss` and
    /// uses `/api/agent/stream`. When `broker.ca_certificate` is present, its
    /// certificates are added to the public roots used by rustls.
    pub async fn connect(config: &Config) -> Result<Self> {
        let uri = {
            let mut url = config.broker.url.clone();

            url.set_path("/api/agent/stream");
            url.set_query(None);
            url.set_fragment(None);
            url.set_scheme(match url.scheme() {
                "http" => "ws",
                "https" => "wss",
                value => return Err(anyhow!("broker URL must use http or https, not {value}")),
            })
            .map_err(|_| anyhow!("failed to derive WebSocket scheme"))?;

            url.to_string()
        };

        let (socket, _) = connect_async_tls_with_config(
            uri,
            None,
            false,
            if let Some(ref path) = config.broker.ca_certificate {
                let certificates = rustls_pemfile::certs(&mut BufReader::new(File::open(path)?))
                    .collect::<std::io::Result<Vec<_>>>()?;

                if certificates.is_empty() {
                    return Err(anyhow!(
                        "CA certificate {} contains no certificates",
                        path.display()
                    ));
                }

                let mut roots = RootCertStore::empty();

                roots.extend(TLS_SERVER_ROOTS.iter().cloned());

                for certificate in certificates {
                    roots.add(certificate)?;
                }

                Some(Connector::Rustls(Arc::new(
                    ClientConfig::builder()
                        .with_root_certificates(roots)
                        .with_no_client_auth(),
                )))
            } else {
                None
            },
        )
        .await?;

        let (mut sender, mut receiver) = socket.split();
        let (input, input_receiver) = unbounded_channel();
        let (output, mut output_receiver) = unbounded_channel::<Vec<u8>>();

        // Own the read half independently; an empty binary frame is not a
        // valid Gateway item because Transport frames must be contiguous.
        tokio::spawn(async move {
            while let Some(message) = receiver.next().await {
                match message {
                    Ok(Message::Binary(bytes)) => {
                        if !bytes.is_empty() && input.send(bytes.to_vec()).is_err() {
                            break;
                        }
                    }
                    // tungstenite automatically answers Ping frames with Pong.
                    Ok(Message::Ping(_)) | Ok(Message::Pong(_)) => {}
                    Ok(Message::Close(_)) | Err(_) => break,
                    Ok(Message::Text(_)) | Ok(Message::Frame(_)) => {}
                }
            }
        });

        // Drain application data before sending a keepalive tick. The Ping is
        // a WebSocket control frame, not a Gateway protocol payload.
        tokio::spawn(async move {
            let mut ping = tokio::time::interval(Duration::from_secs(20));
            ping.tick().await;

            loop {
                tokio::select! {
                    biased;
                    message = output_receiver.recv() => {
                        let Some(message) = message else {
                            break;
                        };

                        if sender.send(Message::Binary(message.into())).await.is_err() {
                            break;
                        }
                    }
                    _ = ping.tick() => {
                        if sender
                            .send(Message::Ping(b"nictus".as_slice().into()))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                }
            }
        });

        Ok(Self {
            input: Mutex::new(input_receiver),
            output,
        })
    }
}

#[async_trait]
impl Transport for Socket {
    async fn receive(&self) -> std::io::Result<Option<Vec<u8>>> {
        Ok(self.input.lock().await.recv().await)
    }

    async fn send(&self, data: Vec<u8>) -> std::io::Result<()> {
        self.output
            .send(data)
            .map_err(|_| std::io::Error::other("WebSocket writer closed"))
    }
}
