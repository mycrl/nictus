use std::{sync::Arc, time::Duration};

use anyhow::Result;
use futures_util::{StreamExt, stream::BoxStream};
use nictus_core::Nictus;
use nictus_gateway::{
    GatewayConnection, GatewayFault, Session as SessionConfig, SessionFuture, SessionHandler,
    Signal, SignalInput, SignalOutput, VideoCapabilities, VideoResolution,
    agent::{AgentClient, serve_agent_sessions},
};
use tokio::time::sleep;

use crate::{
    Args, monitor,
    session::{AgentMediaSession, Convert},
};

/// One registered agent and its heartbeat lifecycle.
pub struct AgentRunner;

impl AgentRunner {
    /// Registers and runs an agent until the connection exits.
    pub async fn run(args: Args, nictus: Arc<Nictus>) -> Result<()> {
        loop {
            if let Err(error) = Self::register(args.clone(), Arc::clone(&nictus)).await {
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

        let endpoint = args.broker_url.as_str();
        let connection =
            GatewayConnection::connect(endpoint, args.broker_ca_certificate.as_deref()).await?;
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
        .await?;
        let agent_id = client.agent_id().to_owned();

        tracing::info!(%agent_id, broker = %endpoint, "agent registered");

        let mut gateway_sessions = tokio::spawn(serve_agent_sessions(
            connection.clone(),
            agent_id,
            Arc::new(AgentSessions {
                args: args.clone(),
                nictus,
            }),
        ));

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

        let snapshot = tokio::spawn(monitor::SnapshotMonitor::run(client.clone(), args.clone()));

        let result = tokio::select! {
            result = &mut heartbeat => result?,
            result = &mut gateway_sessions => result?,
        };

        snapshot.abort();
        heartbeat.abort();
        gateway_sessions.abort();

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
        let nictus = Arc::clone(&self.nictus);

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
