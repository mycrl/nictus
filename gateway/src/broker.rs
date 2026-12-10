//! Broker-side gateway protocol services over multiplexed connections.

use std::{
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
};

use anyhow::Result;
use futures_util::{Stream, StreamExt};
use protorpc::{request::Request, response::Response, result::RpcError};
use tokio::sync::{
    mpsc::{UnboundedSender, unbounded_channel},
    oneshot,
};

use tokio_stream::wrappers::UnboundedReceiverStream;

pub use crate::AgentTransport;

use crate::{
    Agent, AgentEvent, AgentSessionMessage, ConsoleSessionMessage, GatewayConnection, GatewayFault,
    Session, SessionBrokerMessage, SessionInfo, SessionParams, Snapshot, VideoCapabilities, proto,
};

const MAX_SNAPSHOT_BYTES: usize = 1024 * 1024;

/// Serves the agent control RPCs over a gateway-owned connection.
pub async fn serve_agent_control<S>(
    connection: &GatewayConnection,
    service: Arc<S>,
    registered: Arc<Mutex<Option<String>>>,
) where
    S: Service,
{
    connection
        .routes()
        .start_service::<proto::server::AgentControlServer<_>>(AgentControlContext {
            service,
            transport: connection.transport(),
            registered,
        })
        .await;
}

/// Serves the console control RPCs over a gateway-owned connection.
pub async fn serve_console_control<S>(
    connection: &GatewayConnection,
    service: Arc<S>,
    console_id: u64,
) where
    S: Service,
{
    connection
        .routes()
        .start_service::<proto::server::ConsoleControlServer<_>>(ConsoleControlContext {
            service,
            console_id,
        })
        .await;
}

/// Application service used by the gateway transport.
///
/// Implementations work exclusively with Rust protocol types. Protocol buffer
/// messages remain private to this crate.
#[protorpc::async_trait]
pub trait Service: Send + Sync + 'static {
    /// Registers an agent and returns its identifier.
    async fn register(
        &self,
        name: String,
        capabilities: VideoCapabilities,
    ) -> Result<String, GatewayFault>;

    /// Refreshes agent liveness.
    async fn send_heartbeat(&self, agent: String) -> Result<(), GatewayFault>;

    /// Returns the latest cached preview for one agent.
    async fn get_snapshot(&self, agent: &str) -> Option<Snapshot>;

    /// Stores one uploaded preview and returns its new revision.
    async fn set_snapshot(&self, agent: &str, jpeg: Vec<u8>) -> Option<u64>;

    /// Returns the current public agent list.
    async fn list_agents(&self) -> Result<Vec<Agent>, GatewayFault>;

    /// Returns the current active-session list.
    async fn list_sessions(&self) -> Result<Vec<SessionInfo>, GatewayFault>;

    /// Attaches the transport for a newly registered agent.
    async fn attach_agent(
        &self,
        agent: String,
        transport: AgentTransport,
    ) -> Result<(), GatewayFault>;

    /// Removes a disconnected agent.
    async fn detach_agent(&self, agent: &str);

    /// Registers one console event receiver.
    async fn attach_console(
        &self,
        id: u64,
        output: UnboundedSender<AgentEvent>,
    ) -> Result<(), GatewayFault>;

    /// Removes one console event receiver.
    async fn detach_console(&self, id: u64);

    /// Validates a session and returns its agent transport.
    async fn open_session(
        &self,
        params: SessionParams,
    ) -> Result<(Session, AgentTransport), GatewayFault>;

    /// Removes one session after either stream half closes.
    async fn session_finished(&self, session: &str);

    /// Runs heartbeat timeout maintenance.
    fn maintain(&self);
}

struct AgentControlContext<S> {
    service: Arc<S>,
    transport: AgentTransport,
    registered: Arc<std::sync::Mutex<Option<String>>>,
}

#[protorpc::async_trait]
impl<S> proto::server::AgentControlServerHandler for AgentControlContext<S>
where
    S: Service,
{
    async fn register(
        &self,
        request: Request<proto::RegisterRequest>,
    ) -> Result<Response<proto::RegisterResponse>, RpcError> {
        let capabilities = request
            .payload
            .capabilities
            .ok_or_else(|| RpcError::invalid_data("agent capabilities are missing"))?
            .try_into()
            .map_err(|error: String| RpcError::invalid_data(&error))?;

        let agent = self
            .service
            .register(request.payload.name, capabilities)
            .await
            .map_err(fault)?;

        self.service
            .attach_agent(agent.clone(), self.transport.clone())
            .await
            .map_err(fault)?;

        *self
            .registered
            .lock()
            .expect("registered agent lock poisoned") = Some(agent.clone());

        Ok(Response::new(proto::RegisterResponse { agent_id: agent }))
    }

    async fn send_heartbeat(
        &self,
        request: Request<proto::AgentRequest>,
    ) -> Result<Response<proto::Empty>, RpcError> {
        self.service
            .send_heartbeat(request.payload.agent)
            .await
            .map_err(fault)?;

        Ok(Response::new(proto::Empty {}))
    }

    async fn upload_snapshot(
        &self,
        request: Request<proto::SnapshotUpload>,
    ) -> Result<Response<proto::SnapshotAck>, RpcError> {
        let agent = self
            .registered
            .lock()
            .expect("registered agent lock poisoned")
            .clone()
            .ok_or_else(|| RpcError::invalid_data("agent is not registered"))?;
        let jpeg = request.payload.jpeg;

        if jpeg.is_empty() {
            return Err(RpcError::invalid_data("snapshot image is empty"));
        }

        if jpeg.len() > MAX_SNAPSHOT_BYTES {
            return Err(RpcError::invalid_data("snapshot image exceeds 1 MiB"));
        }

        let revision = self
            .service
            .set_snapshot(&agent, jpeg)
            .await
            .ok_or_else(|| RpcError::invalid_data("agent is not registered"))?;

        Ok(Response::new(proto::SnapshotAck { revision }))
    }
}

struct ConsoleControlContext<S> {
    service: Arc<S>,
    console_id: u64,
}

#[protorpc::async_trait]
impl<S> proto::server::ConsoleControlServerHandler for ConsoleControlContext<S>
where
    S: Service,
{
    async fn list_agents(
        &self,
        _request: Request<proto::Empty>,
    ) -> Result<Response<proto::AgentList>, RpcError> {
        let agents = self.service.list_agents().await.map_err(fault)?;

        Ok(Response::new(proto::AgentList {
            agents: agents.into_iter().map(Into::into).collect(),
        }))
    }

    async fn list_sessions(
        &self,
        _request: Request<proto::Empty>,
    ) -> Result<Response<proto::SessionList>, RpcError> {
        let sessions = self.service.list_sessions().await.map_err(fault)?;

        Ok(Response::new(proto::SessionList {
            sessions: sessions.into_iter().map(Into::into).collect(),
        }))
    }

    async fn get_snapshot(
        &self,
        request: Request<proto::AgentRequest>,
    ) -> Result<Response<proto::SnapshotResponse>, RpcError> {
        let snapshot = self.service.get_snapshot(&request.payload.agent).await;

        Ok(Response::new(proto::SnapshotResponse {
            snapshot: snapshot.map(Into::into),
        }))
    }

    type WatchEventsStream = protorpc::Stream<Result<proto::AgentEvent, RpcError>>;

    async fn watch_events(
        &self,
        _request: Request<proto::Empty>,
    ) -> Result<Response<Self::WatchEventsStream>, RpcError> {
        let (events_sender, mut events_receiver) = unbounded_channel();
        self.service
            .attach_console(self.console_id, events_sender)
            .await
            .map_err(fault)?;

        let agents = self.service.list_agents().await.map_err(fault)?;
        let (output_sender, output_receiver) = unbounded_channel();
        output_sender
            .send(Ok(proto::AgentEvent::from(AgentEvent::AgentList {
                agents,
            })))
            .map_err(|_| RpcError::terminated())?;

        let (cancel_sender, mut cancel_receiver) = oneshot::channel();
        let service = self.service.clone();
        let console_id = self.console_id;
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut cancel_receiver => break,
                    event = events_receiver.recv() => {
                        let Some(event) = event else {
                            break;
                        };

                        if output_sender.send(Ok(event.into())).is_err() {
                            break;
                        }
                    }
                }
            }

            service.detach_console(console_id).await;
        });

        Ok(Response::new(protorpc::Stream::from(GuardedStream {
            inner: UnboundedReceiverStream::new(output_receiver),
            _cancel: DropSignal(Some(cancel_sender)),
        })))
    }

    type OpenSessionStream = protorpc::Stream<Result<proto::SessionBrokerMessage, RpcError>>;

    async fn open_session(
        &self,
        request: Request<protorpc::Stream<Result<proto::ConsoleSessionMessage, RpcError>>>,
    ) -> Result<Response<Self::OpenSessionStream>, RpcError> {
        let mut console = request.payload;

        let first = console
            .next()
            .await
            .ok_or_else(RpcError::invalid_stream)?
            .map_err(|error| RpcError::internal(&error.to_string()))?;
        let ConsoleSessionMessage::Open(params) = ConsoleSessionMessage::try_from(first)
            .map_err(|error| RpcError::invalid_data(&error))?
        else {
            return Err(RpcError::invalid_data("session does not start with Open"));
        };

        let (session, transport) = self.service.open_session(params).await.map_err(fault)?;
        let agent = proto::client::AgentSessionClient::with_transport(transport);

        let (input_sender, input_receiver) = unbounded_channel();
        input_sender
            .send(Ok(AgentSessionMessage::Open(session.clone()).into()))
            .map_err(|_| RpcError::terminated())?;

        let input_task = tokio::spawn(async move {
            while let Some(message) = console.next().await {
                let result = message.and_then(|message| {
                    ConsoleSessionMessage::try_from(message)
                        .map_err(|error| RpcError::invalid_data(&error))
                        .and_then(|message| match message {
                            ConsoleSessionMessage::Signal(signal) => {
                                Ok(AgentSessionMessage::Signal(signal).into())
                            }
                            ConsoleSessionMessage::Open(_) => {
                                Err(RpcError::invalid_data("session was already opened"))
                            }
                        })
                });

                if input_sender.send(result).is_err() {
                    break;
                }
            }
        });

        let mut agent_output = match agent
            .open(Request::new(protorpc::Stream::from(
                UnboundedReceiverStream::new(input_receiver),
            )))
            .await
        {
            Ok(response) => response.payload,
            Err(error) => {
                input_task.abort();
                self.service.session_finished(&session.id).await;

                return Err(RpcError::internal(&error.to_string()));
            }
        };

        let (output_sender, output_receiver) = unbounded_channel();
        output_sender
            .send(Ok(proto::SessionBrokerMessage::from(session.clone())))
            .map_err(|_| RpcError::terminated())?;

        let (cancel_sender, mut cancel_receiver) = oneshot::channel();
        let service = self.service.clone();
        let session_id = session.id;
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut cancel_receiver => break,
                    message = agent_output.next() => {
                        let Some(message) = message else {
                            break;
                        };

                        let message = match message {
                            Ok(message) => SessionBrokerMessage::try_from(message)
                                .map_err(|error| RpcError::invalid_data(&error))
                                .and_then(|message| match message {
                                    SessionBrokerMessage::Signal(signal) => {
                                        Ok(proto::SessionBrokerMessage::from(signal))
                                    }
                                    SessionBrokerMessage::Opened(_) => {
                                        Err(RpcError::invalid_data(
                                            "agent returned an unexpected opened session",
                                        ))
                                    }
                                }),
                            Err(error) => Err(RpcError::internal(&error.to_string())),
                        };

                        if output_sender.send(message).is_err() {
                            break;
                        }
                    }
                }
            }

            input_task.abort();
            service.session_finished(&session_id).await;
        });

        Ok(Response::new(protorpc::Stream::from(GuardedStream {
            inner: UnboundedReceiverStream::new(output_receiver),
            _cancel: DropSignal(Some(cancel_sender)),
        })))
    }
}

fn fault(error: GatewayFault) -> RpcError {
    RpcError::internal(&error.to_string())
}

struct DropSignal(Option<oneshot::Sender<()>>);

impl Drop for DropSignal {
    fn drop(&mut self) {
        if let Some(sender) = self.0.take() {
            let _ = sender.send(());
        }
    }
}

struct GuardedStream<S> {
    inner: S,
    _cancel: DropSignal,
}

impl<S> Stream for GuardedStream<S>
where
    S: Stream + Unpin,
{
    type Item = S::Item;

    fn poll_next(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.inner).poll_next(context)
    }
}
