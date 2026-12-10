use std::sync::Arc;

use anyhow::{Result, anyhow};
use futures_util::StreamExt;
use protorpc::{request::Request, response::Response, result::RpcError};

use tokio_stream::wrappers::ReceiverStream;

use crate::{
    AgentSessionMessage, AgentTransport, GatewayConnection, SessionHandler, SignalInput,
    VideoCapabilities, proto,
};

/// Connected native agent.
#[derive(Clone)]
pub struct AgentClient {
    inner: Arc<AgentInner>,
}

struct AgentInner {
    control: proto::client::AgentControlClient<AgentTransport>,
    agent_id: String,
}

impl AgentClient {
    /// Registers over one gateway-owned connection.
    pub async fn register(
        connection: &GatewayConnection,
        name: String,
        capabilities: VideoCapabilities,
    ) -> Result<Self> {
        let client = proto::client::AgentControlClient::with_transport(connection.transport());
        let response = client
            .register(Request::new(proto::RegisterRequest {
                name,
                capabilities: Some(capabilities.into()),
            }))
            .await
            .map_err(|error| anyhow!("{error:?}"))?
            .into_inner();

        Ok(Self {
            inner: Arc::new(AgentInner {
                control: client,
                agent_id: response.agent_id,
            }),
        })
    }

    /// Returns the broker-assigned agent identifier.
    pub fn agent_id(&self) -> &str {
        &self.inner.agent_id
    }

    /// Sends one heartbeat.
    pub async fn send_heartbeat(&self) -> Result<()> {
        self.inner
            .control
            .send_heartbeat(Request::new(proto::AgentRequest {
                agent: self.inner.agent_id.clone(),
            }))
            .await
            .map_err(|error| anyhow!("{error:?}"))?;

        Ok(())
    }

    /// Uploads one console preview and returns the gateway revision.
    pub async fn upload_snapshot(&self, jpeg: Vec<u8>) -> Result<u64> {
        let response = self
            .inner
            .control
            .upload_snapshot(Request::new(proto::SnapshotUpload { jpeg }))
            .await
            .map_err(|error| anyhow!("{error:?}"))?
            .into_inner();

        Ok(response.revision)
    }
}

/// Serves broker-opened WebRTC sessions over one gateway connection.
pub async fn serve_agent_sessions(
    connection: Arc<GatewayConnection>,
    handler: Arc<dyn SessionHandler>,
) {
    connection
        .routes()
        .start_service::<proto::server::AgentSessionServer<_>>(AgentSessionService { handler })
        .await;
}

struct AgentSessionService {
    handler: Arc<dyn SessionHandler>,
}

#[protorpc::async_trait]
impl proto::server::AgentSessionServerHandler for AgentSessionService {
    type OpenStream = protorpc::Stream<Result<proto::SessionBrokerMessage, RpcError>>;

    async fn open(
        &self,
        request: Request<protorpc::Stream<Result<proto::AgentSessionMessage, RpcError>>>,
    ) -> Result<Response<Self::OpenStream>, RpcError> {
        let mut input = request.payload;

        let first = input.next().await.ok_or_else(RpcError::invalid_stream)?;
        let first = AgentSessionMessage::try_from(first?)
            .map_err(|error| RpcError::invalid_data(&error))?;

        let AgentSessionMessage::Open(session) = first else {
            return Err(RpcError::invalid_data("session does not start with Open"));
        };

        let (sender, receiver) = tokio::sync::mpsc::channel(32);
        let input_task = tokio::spawn(async move {
            while let Some(message) = input.next().await {
                let Ok(message) = message else {
                    break;
                };

                let Ok(AgentSessionMessage::Signal(signal)) =
                    AgentSessionMessage::try_from(message)
                else {
                    continue;
                };

                if sender.send(signal).await.is_err() {
                    break;
                }
            }
        });

        let input: SignalInput = Box::pin(ReceiverStream::new(receiver));
        let output: crate::SignalOutput = match self.handler.on_session(session, input).await {
            Ok(output) => output,
            Err(error) => {
                input_task.abort();

                return Err(RpcError::internal(&error.to_string()));
            }
        };

        let output = output.map(|signal| {
            signal
                .map(proto::SessionBrokerMessage::from)
                .map_err(|error| RpcError::internal(&error.to_string()))
        });

        Ok(Response::new(protorpc::Stream::from(Box::pin(output))))
    }
}
