//! Broker-side gateway protocol services over multiplexed connections.

use std::{
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};

use futures_util::{Stream, StreamExt, stream};
use protorpc::{request::Request, response::Response, result::RpcError};
use tokio::sync::{
    Mutex,
    mpsc::{UnboundedSender, channel, unbounded_channel},
    oneshot,
};

use tokio_stream::wrappers::{ReceiverStream, UnboundedReceiverStream};

pub use crate::YamuxTransport;

use crate::{
    Agent, AgentEvent, Endpoint, OpenedSession, SESSION_REQUEST_HEADER, SESSION_RESPONSE_HEADER,
    SessionParams, SessionResponse, SystemStatus, decode_header, encode_header, proto,
};

/// Serves an agent connection until it closes and removes the registered agent.
pub async fn serve_agent_control<S>(connection: &Endpoint, service: Arc<S>)
where
    S: Service,
{
    let registered = Arc::new(Mutex::new(None));
    let routes = connection.routes();
    let control =
        routes.start_service::<proto::server::AgentControlServer<_>>(AgentControlContext {
            service: service.clone(),
            transport: connection.transport(),
            registered: registered.clone(),
        });

    tokio::pin!(control);

    tokio::select! {
        _ = &mut control => {}
        _ = connection.closed() => {}
    }

    connection.close();
    let agent = registered.lock().await.take();

    if let Some(agent) = agent {
        service.detach_agent(&agent).await;
    }
}

/// Serves console control and session streams until the connection closes.
pub async fn serve_console<S>(connection: &Endpoint, service: Arc<S>, console_id: u64)
where
    S: Service,
{
    let routes = connection.routes();
    let control =
        routes.start_service::<proto::server::ConsoleControlServer<_>>(ConsoleControlContext {
            service: service.clone(),
            console_id,
        });
    let sessions =
        routes.start_service::<proto::server::AgentSessionServer<_>>(ConsoleSessionService {
            service: service.clone(),
        });

    tokio::pin!(control, sessions);

    tokio::select! {
        _ = &mut control => {}
        _ = &mut sessions => {}
        _ = connection.closed() => {}
    }

    connection.close();
    service.detach_console(console_id).await;
}

/// Application service used by the gateway transport.
///
/// Implementations work exclusively with Rust protocol types. Protocol buffer
/// messages remain private to this crate.
#[protorpc::async_trait]
pub trait Service: Send + Sync + 'static {
    /// Error returned by a broker operation.
    type Error: std::fmt::Display;

    /// Registers an agent and attaches its gateway transport.
    async fn register(&self, agent: Agent, transport: YamuxTransport) -> Result<(), Self::Error>;

    /// Refreshes agent liveness and records its current system state.
    async fn send_heartbeat(&self, agent: &str, state: SystemStatus) -> Result<(), Self::Error>;

    /// Returns the current public agent list.
    async fn list_agents(&self) -> Result<Vec<Agent>, Self::Error>;

    /// Removes a disconnected agent.
    async fn detach_agent(&self, agent: &str);

    /// Registers a console event receiver and returns current state snapshots.
    async fn subscribe_agent(
        &self,
        id: u64,
        output: UnboundedSender<AgentEvent>,
    ) -> Result<Vec<AgentEvent>, Self::Error>;

    /// Removes one console event receiver.
    async fn detach_console(&self, id: u64);

    /// Validates a session request and reserves the selected agent.
    async fn open_session(&self, params: SessionParams) -> Result<OpenedSession, Self::Error>;

    /// Removes one session after the Console closes it and the Agent confirms
    /// that the media session has finished releasing its resources.
    async fn session_finished(&self, session: &str);

    /// Runs heartbeat timeout maintenance.
    fn maintain(&self);
}

struct AgentControlContext<S> {
    service: Arc<S>,
    transport: YamuxTransport,
    registered: Arc<Mutex<Option<String>>>,
}

#[protorpc::async_trait]
impl<S> proto::server::AgentControlServerHandler for AgentControlContext<S>
where
    S: Service,
{
    async fn register(
        &self,
        request: Request<proto::RegisterRequest>,
    ) -> Result<Response<()>, RpcError> {
        let agent = Agent::try_from(
            request
                .payload
                .agent
                .ok_or_else(|| RpcError::invalid_data("agent registration is missing"))?,
        )
        .map_err(|error| RpcError::invalid_data(&error))?;
        let agent_id = agent.id.clone();

        let mut registered = self.registered.lock().await;

        if registered.is_some() {
            return Err(RpcError::invalid_data(
                "connection already registered an agent",
            ));
        }

        if let Err(error) = self.service.register(agent, self.transport.clone()).await {
            return Err(fault(error));
        }

        *registered = Some(agent_id);

        Ok(Response::new(()))
    }

    async fn heartbeat(
        &self,
        request: Request<proto::HeartbeatRequest>,
    ) -> Result<Response<()>, RpcError> {
        let agent = self
            .registered
            .lock()
            .await
            .clone()
            .ok_or_else(|| RpcError::invalid_data("agent is not registered"))?;
        let state = proto::SystemStatusCode::try_from(request.payload.state)
            .map_err(|_| RpcError::invalid_data("unknown system status value"))?
            .try_into()
            .map_err(|error: String| RpcError::invalid_data(&error))?;

        self.service
            .send_heartbeat(&agent, state)
            .await
            .map_err(fault)?;

        Ok(Response::new(()))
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
        _request: Request<()>,
    ) -> Result<Response<proto::ListAgentsResponse>, RpcError> {
        let agents = self.service.list_agents().await.map_err(fault)?;

        Ok(Response::new(proto::ListAgentsResponse {
            agents: agents.into_iter().map(Into::into).collect(),
        }))
    }

    type SubscribeAgentEventStream = protorpc::Stream<Result<proto::AgentEvent, RpcError>>;

    async fn subscribe_agent_event(
        &self,
        _request: Request<()>,
    ) -> Result<Response<Self::SubscribeAgentEventStream>, RpcError> {
        let (events_sender, events_receiver) = unbounded_channel();
        let initial = self
            .service
            .subscribe_agent(self.console_id, events_sender)
            .await
            .map_err(fault)?;

        let (cancel_sender, cancel_receiver) = oneshot::channel();
        let service = self.service.clone();
        let console_id = self.console_id;
        tokio::spawn(async move {
            let _ = cancel_receiver.await;
            service.detach_console(console_id).await;
        });

        let initial = stream::iter(
            initial
                .into_iter()
                .map(|event| Ok::<_, RpcError>(event.into())),
        );

        let live = UnboundedReceiverStream::new(events_receiver)
            .map(|event| Ok::<_, RpcError>(event.into()));

        Ok(Response::new(protorpc::Stream::from(Box::pin(
            GuardedStream {
                inner: initial.chain(live),
                _cancel: DropSignal(Some(cancel_sender)),
            },
        ))))
    }
}

struct ConsoleSessionService<S> {
    service: Arc<S>,
}

#[protorpc::async_trait]
impl<S> proto::server::AgentSessionServerHandler for ConsoleSessionService<S>
where
    S: Service,
{
    type OpenSessionStream = protorpc::Stream<Result<proto::SessionEvent, RpcError>>;

    async fn open_session(
        &self,
        request: Request<protorpc::Stream<Result<proto::SessionEvent, RpcError>>>,
    ) -> Result<Response<Self::OpenSessionStream>, RpcError> {
        let params = SessionParams::try_from(
            decode_header::<proto::OpenSessionRequest>(
                request.get_metadata(),
                SESSION_REQUEST_HEADER,
            )
            .map_err(|error| RpcError::invalid_data(&error))?,
        )
        .map_err(|error| RpcError::invalid_data(&error))?;

        let opened = self.service.open_session(params).await.map_err(fault)?;
        let session_id = opened.id;
        let response_header =
            match encode_header(&proto::OpenSessionResponse::from(SessionResponse {
                ice_server: opened.session.ice_server.clone(),
            })) {
                Ok(header) => header,
                Err(error) => {
                    self.service.session_finished(&session_id).await;

                    return Err(RpcError::internal(&error));
                }
            };

        let request_header = match encode_header(&proto::OpenSessionRequest::from(opened.session)) {
            Ok(header) => header,
            Err(error) => {
                self.service.session_finished(&session_id).await;

                return Err(RpcError::internal(&error));
            }
        };

        let mut console_input = request.payload;
        let (input_sender, input_receiver) = channel(32);
        let (input_closed_sender, mut input_closed_receiver) = oneshot::channel::<()>();
        let input_task = tokio::spawn(async move {
            while let Some(event) = console_input.next().await {
                if input_sender.send(event).await.is_err() {
                    break;
                }
            }

            let _ = input_closed_sender.send(());
        });

        let agent = proto::client::AgentSessionClient::with_transport(opened.transport);
        let mut agent_request = Request::new(protorpc::Stream::from(Box::pin(
            ReceiverStream::new(input_receiver),
        )));

        agent_request.set_timeout(Duration::from_secs(60));
        agent_request
            .metadata
            .insert(SESSION_REQUEST_HEADER.to_owned(), request_header);

        let mut agent_output = match agent.open_session(agent_request).await {
            Ok(response) => response.payload,
            Err(error) => {
                input_task.abort();
                self.service.session_finished(&session_id).await;

                return Err(error);
            }
        };

        let (output_sender, output_receiver) = channel(32);
        let (cancel_sender, mut cancel_receiver) = oneshot::channel::<()>();
        let service = self.service.clone();
        tokio::spawn(async move {
            let mut console_closed = false;

            loop {
                tokio::select! {
                    _ = &mut cancel_receiver, if !console_closed => {
                        console_closed = true;
                        input_task.abort();
                    }
                    _ = &mut input_closed_receiver, if !console_closed => {
                        console_closed = true;
                        input_task.abort();
                    }
                    event = agent_output.next() => {
                        let Some(event) = event else {
                            break;
                        };

                        if !console_closed && output_sender.send(event).await.is_err() {
                            console_closed = true;
                            input_task.abort();
                        }
                    }
                }

                if console_closed {
                    // Closing the Console input lets the Agent end its response
                    // stream. Keep that stream alive and drain it before
                    // releasing the Agent, otherwise an immediate reconnect can
                    // race the previous media session's teardown.
                    let _ = tokio::time::timeout(Duration::from_secs(30), async {
                        while agent_output.next().await.is_some() {}
                    })
                    .await;

                    break;
                }
            }

            input_task.abort();
            service.session_finished(&session_id).await;
        });

        let mut response = Response::new(protorpc::Stream::from(Box::pin(GuardedStream {
            inner: ReceiverStream::new(output_receiver),
            _cancel: DropSignal(Some(cancel_sender)),
        })));

        response
            .metadata
            .insert(SESSION_RESPONSE_HEADER.to_owned(), response_header);

        Ok(response)
    }
}

fn fault(error: impl std::fmt::Display) -> RpcError {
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
