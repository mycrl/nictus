use std::{
    fs::File,
    io::{self, BufReader},
    path::Path,
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use futures_util::{SinkExt, StreamExt, stream::BoxStream};
use nictus_core::Nictus;
use nictus_gateway::{
    GatewayConnection, GatewayFault, Session as SessionConfig, SessionFuture, SessionHandler,
    Signal, SignalInput, SignalOutput, Transport, VideoCapabilities, VideoResolution,
    agent::{AgentClient, serve_agent_sessions},
    async_trait,
};

use rustls::{ClientConfig, RootCertStore};
use tokio::{
    sync::{
        Mutex,
        mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    },
    time::sleep,
};

use tokio_tungstenite::{Connector, connect_async_tls_with_config, tungstenite::Message};
use url::Url;
use webpki_roots::TLS_SERVER_ROOTS;

use crate::{
    Args, monitor,
    session::{AgentMediaSession, Convert},
};

/// One registered agent and its heartbeat lifecycle.
pub struct BrokerService;

impl BrokerService {
    /// Registers and runs an agent until the connection exits.
    pub async fn run(args: Args, nictus: Arc<Nictus>) -> Result<()> {
        loop {
            if let Err(error) = Self::register(args.clone(), nictus.clone()).await {
                tracing::warn!(%error, "broker connection lost");
            }

            sleep(Duration::from_secs(args.broker_reconnect_interval)).await;
        }
    }

    async fn register(args: Args, nictus: Arc<Nictus>) -> Result<()> {
        let mut resolutions = Vec::with_capacity(args.capture_resolutions.len());
        for resolution in &args.capture_resolutions {
            let resolution = VideoResolution {
                width: resolution.width,
                height: resolution.height,
            };

            if !resolutions.contains(&resolution) {
                resolutions.push(resolution);
            }
        }

        let mut frame_rates = Vec::with_capacity(args.capture_frame_rates.len());
        for frame_rate in &args.capture_frame_rates {
            if !frame_rates.contains(frame_rate) {
                frame_rates.push(*frame_rate);
            }
        }

        let websocket_url = {
            let mut url = Url::parse(args.broker_url.trim())
                .context("broker.address must be a valid HTTP or HTTPS URL")?;

            url.set_path("/api/agent/stream");
            url.set_query(None);
            url.set_fragment(None);
            url.set_scheme(match url.scheme() {
                "http" => "ws",
                "https" => "wss",
                value => bail!("broker.address must use http or https, not {value}"),
            })
            .map_err(|_| anyhow!("failed to derive WebSocket scheme"))?;

            url.to_string()
        };

        let io = connect(&websocket_url, args.broker_ca_certificate.as_deref()).await?;
        let connection = Arc::new(GatewayConnection::client(io)?);
        let mut agent_service = tokio::spawn(serve_agent_sessions(
            connection.clone(),
            Arc::new(AgentSessions {
                args: args.clone(),
                nictus,
            }),
        ));

        let client = AgentClient::register(
            &connection,
            args.name.clone(),
            VideoCapabilities {
                codecs: args
                    .stream_codecs
                    .iter()
                    .map(|it| it.id.convert())
                    .collect(),
                resolutions,
                frame_rates,
            },
        )
        .await;

        let client = match client {
            Ok(client) => client,
            Err(error) => {
                agent_service.abort();

                return Err(error);
            }
        };

        tracing::info!(
            agent_id = %client.agent_id(),
            broker = %websocket_url,
            "agent registered"
        );

        let mut heartbeat = {
            let client = client.clone();
            let interval = Duration::from_secs(args.broker_heartbeat_interval.max(1));

            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(interval).await;

                    client.send_heartbeat().await?;
                }
            })
        };

        let snapshot = tokio::spawn(monitor::Monitor::run(client.clone(), args.clone()));

        let result = tokio::select! {
            _ = connection.closed() => Ok(()),
            result = &mut heartbeat => result?,
            result = &mut agent_service => {
                result?;

                Ok(())
            }
        };

        snapshot.abort();
        heartbeat.abort();
        connection.close();
        agent_service.abort();

        result
    }
}

struct AgentSessions {
    args: Args,
    nictus: Arc<Nictus>,
}

impl SessionHandler for AgentSessions {
    fn on_session(&self, session: SessionConfig, input: SignalInput) -> SessionFuture {
        let args = self.args.clone();
        let nictus = self.nictus.clone();

        Box::pin(async move {
            let (output, receiver) = futures_channel::mpsc::channel(32);

            AgentMediaSession::spawn(output, input, session, &args, nictus)
                .map_err(|error| GatewayFault::new(format!("{error:#}")))?;

            Ok(
                Box::pin(receiver.map(Ok)) as BoxStream<'static, Result<Signal, GatewayFault>>
                    as SignalOutput,
            )
        })
    }
}

async fn connect(url: &str, ca_certificate: Option<&Path>) -> Result<WebSocketTransport> {
    let (socket, _) = connect_async_tls_with_config(
        url,
        None,
        false,
        ca_certificate.map(create_tls_connector).transpose()?,
    )
    .await?;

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
    let certificates = rustls_pemfile::certs(&mut BufReader::new(File::open(path)?))
        .collect::<Result<Vec<_>, _>>()?;

    if certificates.is_empty() {
        bail!("CA certificate {} contains no certificates", path.display());
    }

    let mut roots = RootCertStore::empty();

    roots.extend(TLS_SERVER_ROOTS.iter().cloned());

    for certificate in certificates {
        roots.add(certificate)?;
    }

    Ok(Connector::Rustls(Arc::new(
        ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth(),
    )))
}

struct WebSocketTransport {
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
