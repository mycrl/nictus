//! Agent-side Broker and Gateway service orchestration.
//!
//! This module owns the lifetime of the Gateway endpoint. It registers the
//! configured sources, exposes the RPC services used to open sessions, keeps
//! the Agent alive with heartbeats, and reconnects after the endpoint exits.

mod compatible;
mod session;
mod socket;

use std::{ops::Deref, sync::Arc, time::Duration};

use anyhow::Result;
use nictus_core::capture::video::list_monitors;
use nictus_gateway::{
    Agent, Endpoint, SessionHandler, SessionOptions, Signal, Source, SourceType, SystemStatus,
    agent::{AgentClient, serve_agent_sessions},
    async_trait,
};

use tokio::{
    sync::mpsc::{UnboundedReceiver, unbounded_channel},
    time::sleep,
};

use self::{
    compatible::Convert,
    session::{Signaling, StreamSessionManager},
    socket::Socket,
};

use crate::configure::Config;

/// Thin owner around the Gateway agent control client.
///
/// `Deref` keeps heartbeat and identifier access on the client without
/// duplicating those methods in the application layer.
struct BrokerService(AgentClient);

impl Deref for BrokerService {
    type Target = AgentClient;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl BrokerService {
    /// Registers this Agent and its configured sources on `endpoint`.
    ///
    /// Monitor names default to the primary display's friendly name. Source
    /// identifiers are process-local values generated while deserializing the
    /// configuration, so every reconnect advertises the same identifiers.
    async fn connect(config: &Config, endpoint: Arc<Endpoint>) -> Result<Self> {
        let monitors = list_monitors()?;

        let agent = AgentClient::register(
            &endpoint,
            Agent {
                id: config.id.clone(),
                name: config.name.clone(),
                sources: config
                    .sources
                    .iter()
                    .map(|item| match item {
                        crate::configure::Source::Monitor(item) => {
                            let name = match &item.name {
                                Some(name) => name.clone(),
                                None => monitors
                                    .iter()
                                    .find(|monitor| monitor.primary)
                                    .or_else(|| monitors.first())
                                    .map(|monitor| monitor.name.clone())
                                    .ok_or_else(|| {
                                        anyhow::anyhow!("no active monitor available")
                                    })?,
                            };

                            Ok(Source {
                                id: item.id.clone(),
                                name,
                                kind: SourceType::Monitor,
                                capabilities: item.capabilities.clone().convert(),
                            })
                        }
                        crate::configure::Source::Game(item) => Ok(Source {
                            id: item.id.clone(),
                            name: item.name.clone(),
                            kind: SourceType::Game,
                            capabilities: item.capabilities.clone().convert(),
                        }),
                    })
                    .collect::<Result<Vec<_>>>()?,
            },
        )
        .await?;

        Ok(Self(agent))
    }
}

/// Gateway callback that turns one RPC session into an Agent media session.
struct OpenSessionHandler {
    manager: Arc<StreamSessionManager>,
}

#[async_trait]
impl SessionHandler for OpenSessionHandler {
    type Error = anyhow::Error;

    /// Creates one media session and bridges the RPC signaling stream to it.
    ///
    /// The Gateway-owned input stream is forwarded to the receiver used by
    /// [`Signaling`]. The returned receiver carries outbound signals back to
    /// the Broker. Closing the input stream closes the media session even when
    /// the peer stops sending signals without an explicit close event.
    async fn on_session(
        &self,
        options: SessionOptions,
        mut input: UnboundedReceiver<Signal>,
    ) -> Result<UnboundedReceiver<Signal>, Self::Error> {
        let source_id = options.source_id.clone();
        let (input_sender, input_receiver) = unbounded_channel();
        let (output_sender, output_receiver) = unbounded_channel();

        let mut session = match self
            .manager
            .create_session(options, Signaling::new(output_sender, input_receiver))
            .await
        {
            Ok(session) => session,
            Err(error) => {
                tracing::warn!(%source_id, %error, "failed to open media session");

                return Err(error);
            }
        };

        tracing::info!(%source_id, "media session opened");

        tokio::spawn(async move {
            while let Some(signal) = input.recv().await {
                if input_sender.send(signal).is_err() {
                    break;
                }
            }

            session.close().await;
        });

        Ok(output_receiver)
    }
}

/// Long-lived Agent service.
///
/// One `Service` keeps the shared session manager, including its Core runtime
/// and game bridge listener, while each call to [`Self::worker`] creates a new
/// Broker transport after a failure.
pub struct Service {
    config: Config,
    manager: Arc<StreamSessionManager>,
}

impl Service {
    /// Creates the shared Core and game-session infrastructure.
    ///
    /// Core must already be initialized by [`crate::main`] before this
    /// constructor creates a [`nictus_core::Nictus`] runtime.
    pub fn new(config: Config) -> Result<Self> {
        Ok(Self {
            manager: Arc::new(StreamSessionManager::new(config.clone())?),
            config,
        })
    }

    /// Runs the reconnect loop until the process is terminated.
    ///
    /// A Broker or transport failure ends only the current worker; the next
    /// attempt starts after five seconds and reuses the session manager.
    pub async fn run(self) -> Result<()> {
        loop {
            if let Err(err) = self.worker().await {
                tracing::warn!("service running failed, error = {err}");
            }

            sleep(Duration::from_secs(5)).await;
        }
    }

    /// Runs one Broker connection until its Gateway endpoint closes.
    ///
    /// The heartbeat and session service share the same multiplexed endpoint.
    /// Returning from this method tells [`Self::run`] to reconnect.
    async fn worker(&self) -> Result<()> {
        let endpoint = Arc::new(Endpoint::client(Socket::connect(&self.config).await?));
        let session_endpoint = endpoint.clone();
        let manager = self.manager.clone();
        let mut service = tokio::spawn(async move {
            serve_agent_sessions(&session_endpoint, Arc::new(OpenSessionHandler { manager })).await;
        });

        let broker = match BrokerService::connect(&self.config, endpoint.clone()).await {
            Ok(broker) => broker,
            Err(error) => {
                service.abort();
                let _ = service.await;

                return Err(error);
            }
        };

        let mut heartbeat = tokio::spawn(async move {
            loop {
                sleep(Duration::from_secs(2)).await;

                if let Err(err) = broker.send_heartbeat(SystemStatus::Active).await {
                    tracing::warn!("failed to send heartbeat, error = {err}");

                    break;
                }
            }
        });

        tokio::select! {
            _ = endpoint.closed() => {},
            _ = &mut heartbeat => {},
            _ = &mut service => {}
        };

        service.abort();
        heartbeat.abort();
        let _ = (service.await, heartbeat.await);

        Ok(())
    }
}
