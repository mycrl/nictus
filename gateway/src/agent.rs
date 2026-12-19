use std::{collections::HashMap, sync::Arc};

use anyhow::{Result, anyhow};
use futures_util::StreamExt;
use parking_lot::Mutex;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio_stream::wrappers::UnboundedReceiverStream;
use tonic::Request;

use crate::{
    GatewayConnection, Session, SessionHandler, Signal, SignalInput, VideoCapabilities, proto,
};

/// Connected native agent.
#[derive(Clone)]
pub struct AgentClient {
    inner: Arc<AgentInner>,
}

struct AgentInner {
    control: proto::agent_control_client::AgentControlClient<tonic::transport::Channel>,
    agent_id: String,
}

impl AgentClient {
    /// Registers over one tonic channel.
    pub async fn register(
        connection: &GatewayConnection,
        name: String,
        capabilities: VideoCapabilities,
    ) -> Result<Self> {
        let mut client = proto::agent_control_client::AgentControlClient::new(connection.channel());
        let response = client
            .register(Request::new(proto::RegisterRequest {
                name,
                capabilities: Some(capabilities.into()),
            }))
            .await
            .map_err(|error| anyhow!("failed to register agent: {error}"))?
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
        let mut control = self.inner.control.clone();
        control
            .send_heartbeat(Request::new(proto::AgentRequest {
                agent: self.inner.agent_id.clone(),
            }))
            .await
            .map_err(|error| anyhow!("failed to send agent heartbeat: {error}"))?;

        Ok(())
    }

    /// Uploads one console preview and returns the gateway revision.
    pub async fn upload_snapshot(&self, jpeg: Vec<u8>) -> Result<u64> {
        let mut control = self.inner.control.clone();
        let response = control
            .upload_snapshot(Request::new(proto::SnapshotUpload {
                agent: self.inner.agent_id.clone(),
                jpeg,
            }))
            .await
            .map_err(|error| anyhow!("failed to upload snapshot: {error}"))?
            .into_inner();

        Ok(response.revision)
    }
}

/// Serves broker-opened WebRTC sessions over one long-lived tonic stream.
///
/// The stream starts with the registered agent identifier. Broker messages
/// contain immutable session metadata or signaling for one session; agent
/// messages use the same session identifier to route signals and closure back
/// to the Broker.
pub async fn serve_agent_sessions(
    connection: GatewayConnection,
    agent_id: String,
    handler: Arc<dyn SessionHandler>,
) -> Result<()> {
    let mut client = proto::agent_session_client::AgentSessionClient::new(connection.channel());
    let (outgoing, outgoing_receiver) = unbounded_channel::<proto::AgentSessionRequest>();

    outgoing
        .send(proto::AgentSessionRequest {
            message: Some(proto::agent_session_request::Message::Hello(
                proto::AgentRelayHello { agent: agent_id },
            )),
        })
        .map_err(|_| anyhow!("agent session channel closed before registration"))?;

    let mut incoming = client
        .serve(UnboundedReceiverStream::new(outgoing_receiver))
        .await
        .map_err(|error| anyhow!("failed to open agent relay: {error}"))?
        .into_inner();
    let routes = Arc::new(Mutex::new(HashMap::<String, UnboundedSender<Signal>>::new()));

    while let Some(message) = incoming
        .message()
        .await
        .map_err(|error| anyhow!("agent relay failed: {error}"))?
    {
        let Some(message) = message.message else {
            continue;
        };

        match message {
            proto::broker_session_message::Message::Open(session) => {
                let session = Session::try_from(session)
                    .map_err(|error| anyhow!("invalid session from broker: {error}"))?;
                let session_id = session.id.clone();
                let (input, input_receiver) = unbounded_channel();

                routes.lock().insert(session_id.clone(), input);
                let output = outgoing.clone();
                let session_routes = Arc::clone(&routes);
                let session_handler = Arc::clone(&handler);
                let task_session = session_id.clone();

                tokio::spawn(async move {
                    let input: SignalInput = Box::pin(UnboundedReceiverStream::new(input_receiver));
                    let result = async {
                        let mut signals = session_handler.on_session(session, input).await?;

                        while let Some(signal) = signals.next().await {
                            let signal = signal?;
                            let message = proto::AgentSessionRequest {
                                message: Some(proto::agent_session_request::Message::Signal(
                                    proto::SessionSignal {
                                        session: task_session.clone(),
                                        signal: Some(signal.into()),
                                    },
                                )),
                            };

                            output
                                .send(message)
                                .map_err(|_| anyhow!("agent relay is closed"))?;
                        }

                        Ok::<(), anyhow::Error>(())
                    }
                    .await;

                    if let Err(error) = result {
                        tracing::warn!(
                            session = %task_session,
                            %error,
                            "agent session stream ended"
                        );
                    }

                    session_routes.lock().remove(&session_id);
                    let _ = output.send(proto::AgentSessionRequest {
                        message: Some(proto::agent_session_request::Message::Close(
                            proto::SessionClose {
                                session: task_session,
                            },
                        )),
                    });
                });
            }
            proto::broker_session_message::Message::Signal(message) => {
                let Some(proto_signal) = message.signal else {
                    continue;
                };
                let Ok(signal) = Signal::try_from(proto_signal) else {
                    continue;
                };

                if let Some(input) = routes.lock().get(&message.session) {
                    let _ = input.send(signal);
                }
            }
            proto::broker_session_message::Message::Close(close) => {
                routes.lock().remove(&close.session);
            }
        }
    }

    routes.lock().clear();

    Ok(())
}
