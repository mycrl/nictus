//! Broker-side tonic services for agent control, console discovery, and
//! multiplexed session signaling.

use std::{
    collections::HashMap,
    net::SocketAddr,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    task::{Context, Poll},
};

use anyhow::{Context as _, Result};
use futures_util::{Stream, StreamExt};
use parking_lot::Mutex;
use tokio::sync::{
    mpsc::{UnboundedSender, unbounded_channel},
    oneshot,
};
use tokio_stream::wrappers::UnboundedReceiverStream;
use tonic::{
    Request, Response, Status,
    transport::{Identity, Server, ServerTlsConfig},
};

use crate::{
    Agent, AgentEvent, ConsoleSessionMessage, GatewayFault, Session, SessionBrokerMessage,
    SessionInfo, SessionParams, Signal, Snapshot, VideoCapabilities, proto,
};

const MAX_SNAPSHOT_BYTES: usize = 1024 * 1024;

static NEXT_CONSOLE_ID: AtomicU64 = AtomicU64::new(1);

/// TLS certificate chain and private key for a tonic Broker server.
#[derive(Clone, Debug)]
pub struct GatewayTls {
    /// PEM-encoded certificate chain.
    pub certificate: Vec<u8>,
    /// PEM-encoded private key.
    pub private_key: Vec<u8>,
}

/// One agent's live tonic relay back to its request stream.
#[derive(Clone)]
pub struct AgentLink {
    outbound: UnboundedSender<proto::BrokerSessionMessage>,
    routes: Arc<Mutex<HashMap<String, UnboundedSender<Signal>>>>,
}

impl AgentLink {
    fn new(outbound: UnboundedSender<proto::BrokerSessionMessage>) -> Self {
        Self {
            outbound,
            routes: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn open_session(
        &self,
        session: &Session,
    ) -> Result<tokio::sync::mpsc::UnboundedReceiver<Signal>, GatewayFault> {
        let (input, receiver) = unbounded_channel();
        self.routes.lock().insert(session.id.clone(), input);

        if self
            .outbound
            .send(proto::BrokerSessionMessage {
                message: Some(proto::broker_session_message::Message::Open(
                    session.clone().into(),
                )),
            })
            .is_err()
        {
            self.routes.lock().remove(&session.id);
            return Err(GatewayFault::new("agent relay is closed"));
        }

        Ok(receiver)
    }

    fn send_signal(&self, session: &str, signal: Signal) -> Result<(), GatewayFault> {
        self.outbound
            .send(proto::BrokerSessionMessage {
                message: Some(proto::broker_session_message::Message::Signal(
                    proto::SessionSignal {
                        session: session.to_owned(),
                        signal: Some(signal.into()),
                    },
                )),
            })
            .map_err(|_| GatewayFault::new("agent relay is closed"))
    }

    fn route_signal(&self, session: &str, signal: Signal) {
        let route = self.routes.lock().get(session).cloned();

        if let Some(route) = route {
            let _ = route.send(signal);
        }
    }

    fn finish_session(&self, session: &str) {
        self.routes.lock().remove(session);
    }

    fn close_session(&self, session: &str) {
        self.finish_session(session);
        let _ = self.outbound.send(proto::BrokerSessionMessage {
            message: Some(proto::broker_session_message::Message::Close(
                proto::SessionClose {
                    session: session.to_owned(),
                },
            )),
        });
    }

    fn clear_sessions(&self) {
        self.routes.lock().clear();
    }
}

/// Application service used by the gateway's tonic transport.
///
/// Implementations work exclusively with Rust protocol types. Protocol buffer
/// messages, gRPC status mapping, and HTTP/2 streaming remain inside this crate.
#[tonic::async_trait]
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

    /// Attaches the live relay for a registered agent.
    async fn attach_agent(&self, agent: String, link: AgentLink) -> Result<(), GatewayFault>;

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

    /// Validates a session and returns its agent relay.
    async fn open_session(
        &self,
        params: SessionParams,
    ) -> Result<(Session, AgentLink), GatewayFault>;

    /// Removes one session after either stream half closes.
    async fn session_finished(&self, session: &str);

    /// Runs heartbeat timeout maintenance.
    fn maintain(&self);
}

/// Tonic server around one application [`Service`].
pub struct GatewayBroker<S> {
    service: Arc<S>,
}

impl<S> GatewayBroker<S>
where
    S: Service,
{
    /// Creates a broker server around one application service.
    pub fn new(service: S) -> Self {
        Self {
            service: Arc::new(service),
        }
    }

    /// Serves Agent, Console, and session relay gRPC services until shutdown.
    pub async fn serve(self, bind: SocketAddr, tls: Option<GatewayTls>) -> Result<()> {
        let maintenance = {
            let service = Arc::clone(&self.service);

            tokio::spawn(async move {
                let mut interval = tokio::time::interval(std::time::Duration::from_secs(5));

                loop {
                    interval.tick().await;
                    service.maintain();
                }
            })
        };

        let mut server = Server::builder();
        if let Some(tls) = tls {
            server = server
                .tls_config(
                    ServerTlsConfig::new()
                        .identity(Identity::from_pem(tls.certificate, tls.private_key)),
                )
                .context("failed to configure broker TLS")?;
        }

        let result = server
            .add_service(proto::agent_control_server::AgentControlServer::new(
                AgentControlService {
                    service: Arc::clone(&self.service),
                },
            ))
            .add_service(proto::console_control_server::ConsoleControlServer::new(
                ConsoleControlService {
                    service: Arc::clone(&self.service),
                },
            ))
            .add_service(proto::agent_session_server::AgentSessionServer::new(
                AgentSessionService {
                    service: Arc::clone(&self.service),
                },
            ))
            .serve_with_shutdown(bind, async {
                let _ = tokio::signal::ctrl_c().await;
            })
            .await;

        maintenance.abort();
        result.context("Broker gRPC server failed")
    }
}

#[derive(Clone)]
struct AgentControlService<S> {
    service: Arc<S>,
}

#[tonic::async_trait]
impl<S> proto::agent_control_server::AgentControl for AgentControlService<S>
where
    S: Service,
{
    async fn register(
        &self,
        request: Request<proto::RegisterRequest>,
    ) -> Result<Response<proto::RegisterResponse>, Status> {
        let request = request.into_inner();
        let capabilities = request
            .capabilities
            .ok_or_else(|| Status::invalid_argument("agent capabilities are missing"))?
            .try_into()
            .map_err(Status::invalid_argument)?;
        let agent_id = self
            .service
            .register(request.name, capabilities)
            .await
            .map_err(fault)?;

        Ok(Response::new(proto::RegisterResponse { agent_id }))
    }

    async fn send_heartbeat(
        &self,
        request: Request<proto::AgentRequest>,
    ) -> Result<Response<proto::Empty>, Status> {
        self.service
            .send_heartbeat(request.into_inner().agent)
            .await
            .map_err(fault)?;

        Ok(Response::new(proto::Empty {}))
    }

    async fn upload_snapshot(
        &self,
        request: Request<proto::SnapshotUpload>,
    ) -> Result<Response<proto::SnapshotAck>, Status> {
        let request = request.into_inner();

        if request.jpeg.is_empty() {
            return Err(Status::invalid_argument("snapshot image is empty"));
        }

        if request.jpeg.len() > MAX_SNAPSHOT_BYTES {
            return Err(Status::invalid_argument("snapshot image exceeds 1 MiB"));
        }

        let revision = self
            .service
            .set_snapshot(&request.agent, request.jpeg)
            .await
            .ok_or_else(|| Status::not_found("agent is not registered"))?;

        Ok(Response::new(proto::SnapshotAck { revision }))
    }
}

#[derive(Clone)]
struct ConsoleControlService<S> {
    service: Arc<S>,
}

#[tonic::async_trait]
impl<S> proto::console_control_server::ConsoleControl for ConsoleControlService<S>
where
    S: Service,
{
    async fn list_agents(
        &self,
        _request: Request<proto::Empty>,
    ) -> Result<Response<proto::AgentList>, Status> {
        let agents = self.service.list_agents().await.map_err(fault)?;

        Ok(Response::new(proto::AgentList {
            agents: agents.into_iter().map(Into::into).collect(),
        }))
    }

    async fn list_sessions(
        &self,
        _request: Request<proto::Empty>,
    ) -> Result<Response<proto::SessionList>, Status> {
        let sessions = self.service.list_sessions().await.map_err(fault)?;

        Ok(Response::new(proto::SessionList {
            sessions: sessions.into_iter().map(Into::into).collect(),
        }))
    }

    async fn get_snapshot(
        &self,
        request: Request<proto::AgentRequest>,
    ) -> Result<Response<proto::SnapshotResponse>, Status> {
        let snapshot = self.service.get_snapshot(&request.into_inner().agent).await;

        Ok(Response::new(proto::SnapshotResponse {
            snapshot: snapshot.map(Into::into),
        }))
    }

    type WatchEventsStream =
        Pin<Box<dyn Stream<Item = Result<proto::AgentEvent, Status>> + Send + 'static>>;

    async fn watch_events(
        &self,
        _request: Request<proto::Empty>,
    ) -> Result<Response<Self::WatchEventsStream>, Status> {
        let console_id = NEXT_CONSOLE_ID.fetch_add(1, Ordering::Relaxed);
        let (event_sender, mut event_receiver) = unbounded_channel();
        self.service
            .attach_console(console_id, event_sender)
            .await
            .map_err(fault)?;

        let agents = self.service.list_agents().await.map_err(fault)?;
        let (output_sender, output_receiver) = unbounded_channel();
        output_sender
            .send(Ok(AgentEvent::AgentList { agents }.into()))
            .map_err(|_| Status::aborted("console event stream closed"))?;

        let (cancel_sender, mut cancel_receiver) = oneshot::channel();
        let service = Arc::clone(&self.service);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut cancel_receiver => break,
                    event = event_receiver.recv() => {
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

        Ok(Response::new(Box::pin(GuardedStream {
            inner: UnboundedReceiverStream::new(output_receiver),
            _cancel: DropSignal(Some(cancel_sender)),
        })))
    }

    type OpenSessionStream =
        Pin<Box<dyn Stream<Item = Result<proto::SessionBrokerMessage, Status>> + Send + 'static>>;

    async fn open_session(
        &self,
        request: Request<tonic::Streaming<proto::ConsoleSessionMessage>>,
    ) -> Result<Response<Self::OpenSessionStream>, Status> {
        let mut console = request.into_inner();
        let first = console
            .message()
            .await?
            .ok_or_else(|| Status::invalid_argument("console session stream is empty"))?;
        let ConsoleSessionMessage::Open(params) =
            ConsoleSessionMessage::try_from(first).map_err(Status::invalid_argument)?
        else {
            return Err(Status::invalid_argument("session does not start with Open"));
        };

        let (session, link) = self.service.open_session(params).await.map_err(fault)?;
        let mut signals = match link.open_session(&session) {
            Ok(signals) => signals,
            Err(error) => {
                self.service.session_finished(&session.id).await;
                return Err(fault(error));
            }
        };
        let (output_sender, output_receiver) = unbounded_channel();
        output_sender
            .send(Ok(SessionBrokerMessage::Opened(session.clone()).into()))
            .map_err(|_| Status::aborted("console session stream closed"))?;

        let input_link = link.clone();
        let input_session = session.id.clone();
        let mut input_task = tokio::spawn(async move {
            while let Ok(Some(message)) = console.message().await {
                let Ok(message) = ConsoleSessionMessage::try_from(message) else {
                    continue;
                };

                let ConsoleSessionMessage::Signal(signal) = message else {
                    continue;
                };

                if input_link.send_signal(&input_session, signal).is_err() {
                    break;
                }
            }
        });

        let forward_sender = output_sender.clone();
        drop(output_sender);
        let mut output_task = tokio::spawn(async move {
            while let Some(signal) = signals.recv().await {
                if forward_sender
                    .send(Ok(SessionBrokerMessage::Signal(signal).into()))
                    .is_err()
                {
                    break;
                }
            }
        });

        let (cancel_sender, cancel_receiver) = oneshot::channel();
        let cleanup_link = link;
        let cleanup_service = Arc::clone(&self.service);
        let cleanup_session = session.id;
        tokio::spawn(async move {
            tokio::select! {
                _ = cancel_receiver => {}
                _ = &mut input_task => {}
                _ = &mut output_task => {}
            }

            input_task.abort();
            output_task.abort();
            cleanup_link.close_session(&cleanup_session);
            cleanup_service.session_finished(&cleanup_session).await;
        });

        Ok(Response::new(Box::pin(GuardedStream {
            inner: UnboundedReceiverStream::new(output_receiver),
            _cancel: DropSignal(Some(cancel_sender)),
        })))
    }
}

#[derive(Clone)]
struct AgentSessionService<S> {
    service: Arc<S>,
}

#[tonic::async_trait]
impl<S> proto::agent_session_server::AgentSession for AgentSessionService<S>
where
    S: Service,
{
    type ServeStream =
        Pin<Box<dyn Stream<Item = Result<proto::BrokerSessionMessage, Status>> + Send + 'static>>;

    async fn serve(
        &self,
        request: Request<tonic::Streaming<proto::AgentSessionRequest>>,
    ) -> Result<Response<Self::ServeStream>, Status> {
        let mut incoming = request.into_inner();
        let first = incoming
            .message()
            .await?
            .ok_or_else(|| Status::invalid_argument("agent relay stream is empty"))?;
        let Some(proto::agent_session_request::Message::Hello(hello)) = first.message else {
            return Err(Status::invalid_argument(
                "agent relay must start with Hello",
            ));
        };
        let agent = hello.agent;
        let (output_sender, output_receiver) = unbounded_channel();
        let link = AgentLink::new(output_sender);
        self.service
            .attach_agent(agent.clone(), link.clone())
            .await
            .map_err(fault)?;

        let input_link = link.clone();
        let input_service = Arc::clone(&self.service);
        let (cancel_sender, mut cancel_receiver) = oneshot::channel();
        let cleanup_link = link;
        let cleanup_service = Arc::clone(&self.service);
        let cleanup_agent = agent.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = &mut cancel_receiver => {}
                _ = async {
                    while let Ok(Some(message)) = incoming.message().await {
                        match message.message {
                            Some(proto::agent_session_request::Message::Signal(message)) => {
                                let Some(proto_signal) = message.signal else {
                                    continue;
                                };
                                let Ok(signal) = Signal::try_from(proto_signal) else {
                                    continue;
                                };

                                input_link.route_signal(&message.session, signal);
                            }
                            Some(proto::agent_session_request::Message::Close(close)) => {
                                input_link.finish_session(&close.session);
                                input_service.session_finished(&close.session).await;
                            }
                            _ => {}
                        }
                    }
                } => {}
            }

            cleanup_link.clear_sessions();
            cleanup_service.detach_agent(&cleanup_agent).await;
        });

        Ok(Response::new(Box::pin(GuardedStream {
            inner: UnboundedReceiverStream::new(output_receiver).map(Ok),
            _cancel: DropSignal(Some(cancel_sender)),
        })))
    }
}

fn fault(error: GatewayFault) -> Status {
    Status::failed_precondition(error.to_string())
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
