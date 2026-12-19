//! Native console client over one tonic channel.

use std::sync::Arc;

use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio_stream::wrappers::UnboundedReceiverStream;
use tonic::{Request, Status};

use crate::{
    Agent, AgentEvent, ConsoleSessionMessage, GatewayConnection, GatewayFault, Session,
    SessionBrokerMessage, SessionInfo, SessionParams, Signal, Snapshot, proto,
};

/// Console control-plane client bound to one tonic channel.
#[derive(Clone)]
pub struct ConsoleClient {
    inner: Arc<ConsoleInner>,
}

struct ConsoleInner {
    client: proto::console_control_client::ConsoleControlClient<tonic::transport::Channel>,
}

impl ConsoleClient {
    /// Creates a console client over an existing gateway connection.
    pub fn new(connection: &GatewayConnection) -> Self {
        Self {
            inner: Arc::new(ConsoleInner {
                client: proto::console_control_client::ConsoleControlClient::new(
                    connection.channel(),
                ),
            }),
        }
    }

    /// Returns all currently connected agents.
    pub async fn list_agents(&self) -> Result<Vec<Agent>, GatewayFault> {
        let mut client = self.inner.client.clone();
        let response = client
            .list_agents(Request::new(proto::Empty {}))
            .await
            .map_err(fault)?;

        response
            .into_inner()
            .agents
            .into_iter()
            .map(Agent::try_from)
            .collect::<Result<Vec<_>, _>>()
            .map_err(GatewayFault::new)
    }

    /// Returns all active sessions without subscribing to session events.
    pub async fn list_sessions(&self) -> Result<Vec<SessionInfo>, GatewayFault> {
        let mut client = self.inner.client.clone();
        let response = client
            .list_sessions(Request::new(proto::Empty {}))
            .await
            .map_err(fault)?;

        response
            .into_inner()
            .sessions
            .into_iter()
            .map(SessionInfo::try_from)
            .collect::<Result<Vec<_>, _>>()
            .map_err(GatewayFault::new)
    }

    /// Returns the latest cached preview image for one agent.
    pub async fn get_snapshot(&self, agent: &str) -> Result<Option<Snapshot>, GatewayFault> {
        let mut client = self.inner.client.clone();
        let response = client
            .get_snapshot(Request::new(proto::AgentRequest {
                agent: agent.to_owned(),
            }))
            .await
            .map_err(fault)?;

        let Some(snapshot) = response.into_inner().snapshot else {
            return Ok(None);
        };

        Snapshot::try_from(snapshot)
            .map(Some)
            .map_err(GatewayFault::new)
    }

    /// Subscribes to agent discovery and preview events.
    pub async fn watch_events(&self) -> Result<ConsoleEventStream, GatewayFault> {
        let mut client = self.inner.client.clone();
        let response = client
            .watch_events(Request::new(proto::Empty {}))
            .await
            .map_err(fault)?;

        Ok(ConsoleEventStream {
            inner: response.into_inner(),
        })
    }

    /// Opens one gateway session and waits for the broker to confirm it.
    pub async fn open_session(
        &self,
        params: SessionParams,
    ) -> Result<ConsoleSession, GatewayFault> {
        let (outgoing, outgoing_receiver) = unbounded_channel();
        outgoing
            .send(proto::ConsoleSessionMessage::from(
                ConsoleSessionMessage::Open(params),
            ))
            .map_err(|_| GatewayFault::new("session request channel closed"))?;

        let mut client = self.inner.client.clone();
        let mut incoming = client
            .open_session(UnboundedReceiverStream::new(outgoing_receiver))
            .await
            .map_err(fault)?
            .into_inner();
        let first = incoming
            .message()
            .await
            .map_err(fault)?
            .ok_or_else(|| GatewayFault::new("session stream closed before opening"))?;
        let SessionBrokerMessage::Opened(session) =
            SessionBrokerMessage::try_from(first).map_err(GatewayFault::new)?
        else {
            return Err(GatewayFault::new("session did not begin with Opened"));
        };

        Ok(ConsoleSession {
            session,
            outgoing,
            incoming,
        })
    }
}

/// Stream of console agent-discovery events.
pub struct ConsoleEventStream {
    inner: tonic::Streaming<proto::AgentEvent>,
}

impl ConsoleEventStream {
    /// Reads the next discovery event.
    pub async fn next(&mut self) -> Option<Result<AgentEvent, GatewayFault>> {
        let message = self.inner.message().await.transpose()?;

        Some(match message {
            Ok(event) => AgentEvent::try_from(event).map_err(GatewayFault::new),
            Err(error) => Err(fault(error)),
        })
    }
}

/// Cloneable signal sender for one console session.
#[derive(Clone)]
pub struct SessionSignalSender {
    outgoing: UnboundedSender<proto::ConsoleSessionMessage>,
}

impl SessionSignalSender {
    /// Queues one WebRTC signaling message for the remote agent.
    pub fn send(&self, signal: Signal) -> bool {
        self.outgoing
            .send(proto::ConsoleSessionMessage::from(
                ConsoleSessionMessage::Signal(signal),
            ))
            .is_ok()
    }
}

/// One open console session over a gateway signaling stream.
///
/// Dropping this value closes the console side of the session.
pub struct ConsoleSession {
    session: Session,
    outgoing: UnboundedSender<proto::ConsoleSessionMessage>,
    incoming: tonic::Streaming<proto::SessionBrokerMessage>,
}

impl ConsoleSession {
    /// Returns the immutable session metadata created by the broker.
    pub fn session(&self) -> &Session {
        &self.session
    }

    /// Returns a cloneable sender for local WebRTC signals.
    pub fn signal_sender(&self) -> SessionSignalSender {
        SessionSignalSender {
            outgoing: self.outgoing.clone(),
        }
    }

    /// Reads the next remote signaling message.
    pub async fn next_signal(&mut self) -> Option<Result<Signal, GatewayFault>> {
        let message = match self.incoming.message().await {
            Ok(Some(message)) => message,
            Ok(None) => return None,
            Err(error) => return Some(Err(fault(error))),
        };

        Some(match SessionBrokerMessage::try_from(message) {
            Ok(SessionBrokerMessage::Signal(signal)) => Ok(signal),
            Ok(SessionBrokerMessage::Opened(_)) => Err(GatewayFault::new(
                "session returned an unexpected Opened message",
            )),
            Err(error) => Err(GatewayFault::new(error)),
        })
    }
}

fn fault(error: Status) -> GatewayFault {
    GatewayFault::new(error.message())
}
