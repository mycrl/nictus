use std::{sync::Arc, time::Duration};

use anyhow::Result;
use futures_util::{StreamExt, stream::BoxStream};
use nictus_core::Nictus;
use nictus_gateway::{
    GatewayConnection, GatewayFault, Session as SessionConfig, SessionFuture, SessionHandler,
    Signal, SignalInput, SignalOutput, VideoCapabilities, VideoCodec, VideoResolution,
    agent::{AgentClient, serve_agent_sessions},
};

use crate::{config::Config, monitor, session::AgentMediaSession, transport};

/// One registered agent and its heartbeat lifecycle.
pub struct Agent;

impl Agent {
    /// Registers and runs an agent until the connection exits.
    pub async fn run(config: Arc<Config>, nictus: Arc<Nictus>) -> Result<()> {
        config.streaming.validate(nictus.graphics())?;

        loop {
            if let Err(error) = Self::register(config.clone(), nictus.clone()).await {
                tracing::warn!(%error, "broker connection lost");
            }

            tokio::time::sleep(Duration::from_secs(config.broker.reconnect_interval)).await;
        }
    }

    async fn register(config: Arc<Config>, nictus: Arc<Nictus>) -> Result<()> {
        let mut resolutions = Vec::with_capacity(config.capture.resolutions.len());
        for resolution in &config.capture.resolutions {
            let resolution = VideoResolution {
                width: resolution.width,
                height: resolution.height,
            };

            if !resolutions.contains(&resolution) {
                resolutions.push(resolution);
            }
        }

        let mut frame_rates = Vec::with_capacity(config.capture.frame_rates.len());
        for frame_rate in &config.capture.frame_rates {
            if !frame_rates.contains(frame_rate) {
                frame_rates.push(*frame_rate);
            }
        }

        let websocket_url = config.broker.websocket_url()?;
        let io =
            transport::connect(&websocket_url, config.broker.ca_certificate.as_deref()).await?;
        let connection = Arc::new(GatewayConnection::client(io)?);
        let mut agent_service = tokio::spawn(serve_agent_sessions(
            connection.clone(),
            Arc::new(AgentSessions {
                config: config.clone(),
                nictus,
            }),
        ));

        let client = AgentClient::register(
            &connection,
            config.broker.name.clone(),
            VideoCapabilities {
                codecs: {
                    let mut codecs = Vec::with_capacity(3);
                    for codec in [VideoCodec::H264, VideoCodec::Hevc, VideoCodec::Av1] {
                        if config.streaming.codec_enabled(codec) {
                            codecs.push(codec);
                        }
                    }

                    codecs
                },
                resolutions,
                frame_rates,
            },
        )
        .await;

        let client = match client {
            Ok(client) => client,
            Err(error) => {
                agent_service.abort();

                return Err(error);
            }
        };

        tracing::info!(
            agent_id = %client.agent_id(),
            broker = %websocket_url,
            "agent registered"
        );

        let mut heartbeat = {
            let client = client.clone();
            let interval = Duration::from_secs(config.broker.heartbeat_interval.max(1));

            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(interval).await;

                    client.send_heartbeat().await?;
                }
            })
        };

        let snapshot = config
            .snapshot
            .enabled
            .then(|| tokio::spawn(monitor::Monitor::run(client.clone(), config.clone())));

        let result = tokio::select! {
            _ = connection.closed() => Ok(()),
            result = &mut heartbeat => result?,
            result = &mut agent_service => {
                result?;

                Ok(())
            }
        };

        if let Some(snapshot) = snapshot {
            snapshot.abort();
        }

        heartbeat.abort();
        connection.close();
        agent_service.abort();

        result
    }
}

struct AgentSessions {
    config: Arc<Config>,
    nictus: Arc<Nictus>,
}

impl SessionHandler for AgentSessions {
    fn on_session(&self, session: SessionConfig, input: SignalInput) -> SessionFuture {
        let config = self.config.clone();
        let nictus = self.nictus.clone();

        Box::pin(async move {
            let (output, receiver) = futures_channel::mpsc::channel(32);

            AgentMediaSession::spawn(output, input, session, &config, nictus)
                .map_err(|error| GatewayFault::new(format!("{error:#}")))?;

            Ok(
                Box::pin(receiver.map(Ok)) as BoxStream<'static, Result<Signal, GatewayFault>>
                    as SignalOutput,
            )
        })
    }
}
