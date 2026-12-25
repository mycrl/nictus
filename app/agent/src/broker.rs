use std::{
    fs::File,
    io::{self, BufReader},
    path::Path,
    sync::Arc,
    time::Duration,
};

use anyhow::{Result, anyhow, bail};
use futures_util::{SinkExt, StreamExt};
use nictus_gateway::{
    AgentRegistration, GameIntegration, GatewayConnection, GatewayFault, Session as SessionConfig,
    SessionFuture, SessionHandler, SessionTarget, SignalInput, Transport, VideoCapabilities,
    VideoResolution,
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
use webpki_roots::TLS_SERVER_ROOTS;

use crate::{
    config::Config,
    game::{Game, GameCatalog},
    session::{Convert, WgcRuntime},
};

/// One live Broker registration and its session service task.
pub struct BrokerRegistration {
    connection: Arc<GatewayConnection>,
    client: AgentClient,
    sessions: tokio::task::JoinHandle<()>,
}

impl BrokerRegistration {
    /// Connects to the Broker and registers the supplied media provider.
    pub async fn connect(
        config: &Config,
        registration: AgentRegistration,
        handler: Arc<dyn SessionHandler>,
    ) -> Result<Self> {
        let websocket_url = broker_websocket_url(config)?;
        let io = connect(&websocket_url, config.broker.ca_certificate.as_deref()).await?;
        let connection = Arc::new(GatewayConnection::client(io)?);
        let sessions = tokio::spawn(serve_agent_sessions(connection.clone(), handler));

        let client =
            match AgentClient::register(&connection, config.name.clone(), registration).await {
                Ok(client) => client,
                Err(error) => {
                    sessions.abort();
                    connection.close();

                    return Err(error);
                }
            };

        tracing::info!(
            agent_id = %client.agent_id(),
            broker = %websocket_url,
            "agent registered"
        );

        Ok(Self {
            connection,
            client,
            sessions,
        })
    }

    /// Starts the Broker heartbeat task for this registration.
    pub fn spawn_heartbeat(&self, config: &Config) -> tokio::task::JoinHandle<Result<()>> {
        let client = self.client.clone();
        let interval = Duration::from_secs(config.broker.heartbeat_interval.max(1));

        tokio::spawn(async move {
            loop {
                tokio::time::sleep(interval).await;
                client.send_heartbeat().await?;
            }
        })
    }

    /// Waits until the Broker transport or session service ends.
    pub async fn wait_closed(&mut self) -> Result<()> {
        tokio::select! {
            _ = self.connection.closed() => Ok(()),
            result = &mut self.sessions => {
                result?;

                Ok(())
            }
        }
    }

    /// Closes the transport and stops accepting new Broker sessions.
    pub fn close(&mut self) {
        self.connection.close();
        self.sessions.abort();
    }
}

pub fn unique_resolutions(config: &Config) -> Vec<VideoResolution> {
    let mut resolutions = Vec::with_capacity(config.capture.monitor.resolutions.len());
    for resolution in &config.capture.monitor.resolutions {
        let resolution = VideoResolution {
            width: resolution.width,
            height: resolution.height,
        };

        if !resolutions.contains(&resolution) {
            resolutions.push(resolution);
        }
    }

    resolutions
}

pub fn unique_frame_rates(config: &Config) -> Vec<u32> {
    let mut frame_rates = Vec::with_capacity(config.capture.monitor.frame_rates.len());
    for frame_rate in &config.capture.monitor.frame_rates {
        if !frame_rates.contains(frame_rate) {
            frame_rates.push(*frame_rate);
        }
    }

    frame_rates
}

/// One registered agent and its heartbeat lifecycle.
pub struct BrokerService;

impl BrokerService {
    /// Registers and runs an agent until the connection exits.
    pub async fn run(config: Config) -> Result<()> {
        let games = Arc::new(GameCatalog::from_config(&config));
        let capabilities = VideoCapabilities {
            codecs: config.codecs.iter().map(|it| it.id.convert()).collect(),
            resolutions: unique_resolutions(&config),
            frame_rates: unique_frame_rates(&config),
        };
        let registration = AgentRegistration {
            desktop: config.capture.monitor.enabled.then(|| capabilities.clone()),
            games: games.games(&capabilities),
        };
        let handler = Arc::new(AgentSessions {
            config: config.clone(),
            games,
            wgc: Arc::new(WgcRuntime::new(config.clone())),
            active: Arc::new(tokio::sync::Semaphore::new(1)),
        });

        loop {
            if let Err(error) = Self::register(&config, registration.clone(), handler.clone()).await
            {
                tracing::warn!(%error, "broker connection lost");
            }

            sleep(Duration::from_secs(config.broker.reconnect_interval)).await;
        }
    }

    async fn register(
        config: &Config,
        registration: AgentRegistration,
        handler: Arc<AgentSessions>,
    ) -> Result<()> {
        let mut broker = BrokerRegistration::connect(config, registration, handler).await?;
        let mut heartbeat = broker.spawn_heartbeat(config);

        let result = tokio::select! {
            result = broker.wait_closed() => result,
            result = &mut heartbeat => result?,
        };

        heartbeat.abort();
        broker.close();

        result
    }
}

fn broker_websocket_url(config: &Config) -> Result<String> {
    let mut url = config.broker.url.clone();

    url.set_path("/api/agent/stream");
    url.set_query(None);
    url.set_fragment(None);
    url.set_scheme(match url.scheme() {
        "http" => "ws",
        "https" => "wss",
        value => bail!("broker URL must use http or https, not {value}"),
    })
    .map_err(|_| anyhow!("failed to derive WebSocket scheme"))?;

    Ok(url.to_string())
}

struct AgentSessions {
    config: Config,
    games: Arc<GameCatalog>,
    wgc: Arc<WgcRuntime>,
    active: Arc<tokio::sync::Semaphore>,
}

impl SessionHandler for AgentSessions {
    fn on_session(&self, session: SessionConfig, input: SignalInput) -> SessionFuture {
        let config = self.config.clone();
        let games = self.games.clone();
        let wgc = self.wgc.clone();
        let active = self.active.clone();

        Box::pin(async move {
            let permit = active
                .try_acquire_owned()
                .map_err(|_| GatewayFault::new("agent already has an active session"))?;

            match session.target.clone() {
                SessionTarget::Desktop => wgc
                    .open_desktop_session(input, session, permit)
                    .map_err(|error| GatewayFault::new(format!("{error:#}"))),
                SessionTarget::Game(game) => {
                    let definition = games.get(&game).ok_or_else(|| {
                        GatewayFault::new(format!("agent game '{game}' is not available"))
                    })?;

                    match definition.integration {
                        GameIntegration::Wgc => wgc
                            .open_game_session(definition, input, session, permit)
                            .map_err(|error| GatewayFault::new(format!("{error:#}"))),
                        GameIntegration::UnrealBridge => Game::new(config, definition)
                            .open_session(session, input, permit)
                            .await
                            .map_err(|error| GatewayFault::new(format!("{error:#}"))),
                    }
                }
            }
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
