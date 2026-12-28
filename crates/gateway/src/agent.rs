//! Agent-side gateway services.

use std::sync::Arc;

use anyhow::{Result, anyhow};
use futures_util::StreamExt;
use protorpc::{request::Request, response::Response, result::RpcError};
use tokio::sync::mpsc;
use tokio_stream::wrappers::UnboundedReceiverStream;

use crate::{
    Agent, Endpoint, SESSION_REQUEST_HEADER, SessionEvent, SessionHandler, SessionOptions,
    SystemStatus, YamuxTransport, decode_header, proto,
};

/// Connected agent control client.
#[derive(Clone)]
pub struct AgentClient {
    inner: Arc<AgentInner>,
}

struct AgentInner {
    control: proto::client::AgentControlClient<YamuxTransport>,
    agent_id: String,
}

impl AgentClient {
    /// Registers one agent over a gateway-owned connection.
    pub async fn register(connection: &Endpoint, agent: Agent) -> Result<Self> {
        let agent_id = agent.id.clone();
        let client = proto::client::AgentControlClient::with_transport(connection.transport());

        client
            .register(Request::new(proto::RegisterRequest {
                agent: Some(agent.into()),
            }))
            .await
            .map_err(|error| anyhow!("{error:?}"))?;

        Ok(Self {
            inner: Arc::new(AgentInner {
                control: client,
                agent_id,
            }),
        })
    }

    /// Returns the Agent-generated identifier used during registration.
    pub fn agent_id(&self) -> &str {
        &self.inner.agent_id
    }

    /// Sends one heartbeat.
    pub async fn send_heartbeat(&self, state: SystemStatus) -> Result<()> {
        self.inner
            .control
            .heartbeat(Request::new(proto::HeartbeatRequest {
                state: proto::SystemStatusCode::from(state) as i32,
            }))
            .await
            .map_err(|error| anyhow!("{error:?}"))?;

        Ok(())
    }
}

/// Serves broker-opened WebRTC sessions over one gateway connection.
pub async fn serve_agent_sessions<H>(connection: &Endpoint, handler: Arc<H>)
where
    H: SessionHandler,
{
    connection
        .routes()
        .start_service::<proto::server::AgentSessionServer<_>>(AgentSessionService { handler })
        .await;
}

struct AgentSessionService<H> {
    handler: Arc<H>,
}

#[protorpc::async_trait]
impl<H> proto::server::AgentSessionServerHandler for AgentSessionService<H>
where
    H: SessionHandler,
{
    type OpenSessionStream = protorpc::Stream<Result<proto::SessionEvent, RpcError>>;

    async fn open_session(
        &self,
        request: Request<protorpc::Stream<Result<proto::SessionEvent, RpcError>>>,
    ) -> Result<Response<Self::OpenSessionStream>, RpcError> {
        let request_header: proto::OpenSessionRequest =
            decode_header(request.get_metadata(), SESSION_REQUEST_HEADER)
                .map_err(|error| RpcError::invalid_data(&error))?;

        let options = SessionOptions::try_from(request_header)
            .map_err(|error| RpcError::invalid_data(&error))?;

        let (input_sender, input) = mpsc::unbounded_channel();
        let mut events = request.payload;
        let input_task = tokio::spawn(async move {
            while let Some(event) = events.next().await {
                let Ok(event) = event else {
                    break;
                };
                let Ok(signal) = SessionEvent::try_from(event) else {
                    break;
                };

                if input_sender.send(signal).is_err() {
                    break;
                }
            }
        });

        let output_receiver = match self.handler.on_session(options, input).await {
            Ok(output) => output,
            Err(error) => {
                input_task.abort();

                return Err(RpcError::internal(&error.to_string()));
            }
        };

        let output = UnboundedReceiverStream::new(output_receiver)
            .map(|signal| Ok::<_, RpcError>(proto::SessionEvent::from(signal)));

        Ok(Response::new(protorpc::Stream::from(Box::pin(output))))
    }
}
