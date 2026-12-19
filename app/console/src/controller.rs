use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use nictus_core::{
    Nictus,
    receiver::{VideoEnhancementConfig, VideoEnhancementQuality, VideoEnhancementState},
    session::MediaSessionState,
};
use nictus_gateway::{
    AgentEvent, GatewayFault, SessionInfo as GatewaySessionInfo, SessionParams, VideoResolution,
    VideoSettings, console::ConsoleClient,
};
use tokio::{
    sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    task::JoinHandle,
    time::MissedTickBehavior,
};
use url::Url;
use winit::event_loop::EventLoopProxy;

use crate::{
    broker,
    command::SessionCommand,
    model::{ActiveSessionView, BrokerStatus, Model},
    session::{SessionContext, SessionEnded},
    window::UserEvent,
};

/// Actions originating from the terminal UI.
#[derive(Debug)]
pub enum UserAction {
    /// Opens a session to one agent with explicit settings.
    Connect {
        /// Target agent identifier.
        agent_id: String,
        /// Requested video settings.
        settings: VideoSettings,
    },
    /// Closes the active session.
    Disconnect,
    /// Toggles decoded audio playback.
    ToggleAudio,
    /// Toggles remote keyboard and mouse input.
    ToggleControl,
    /// Cycles RTX Video enhancement off/Low/Medium/High/Ultra.
    CycleEnhancement,
    /// Reconnects the gateway channel.
    Reconnect,
    /// Exits the console.
    Quit,
}

struct GatewayHandle {
    client: ConsoleClient,
    events_task: JoinHandle<()>,
}

struct ActiveSession {
    token: u64,
    commands: UnboundedSender<SessionCommand>,
}

/// Coordinates gateway discovery, session lifecycle, and TUI actions.
pub struct Controller {
    model: Arc<Model>,
    actions: UnboundedReceiver<UserAction>,
    proxy: EventLoopProxy<UserEvent>,
    nictus: Arc<Nictus>,
    broker_url: Url,
    ca_certificate: Option<PathBuf>,
}

impl Controller {
    /// Creates one controller.
    pub fn new(
        model: Arc<Model>,
        actions: UnboundedReceiver<UserAction>,
        proxy: EventLoopProxy<UserEvent>,
        nictus: Arc<Nictus>,
        broker_url: Url,
        ca_certificate: Option<PathBuf>,
    ) -> Self {
        Self {
            model,
            actions,
            proxy,
            nictus,
            broker_url,
            ca_certificate,
        }
    }

    /// Runs the controller until the user exits or all UI channels close.
    pub async fn run(mut self) {
        let (gateway_events_tx, mut gateway_events_rx) =
            unbounded_channel::<Result<AgentEvent, GatewayFault>>();
        let (session_events_tx, mut session_events_rx) = unbounded_channel::<SessionEnded>();
        let mut gateway: Option<GatewayHandle> = None;
        let mut active: Option<ActiveSession> = None;
        let mut next_token = 1_u64;
        let mut retry_at = Instant::now();
        let mut ticker = tokio::time::interval(Duration::from_millis(250));
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);

        loop {
            tokio::select! {
                action = self.actions.recv() => {
                    let Some(action) = action else {
                        if let Some(active) = &active {
                            let _ = active.commands.send(SessionCommand::Close);
                        }

                        if let Some(gateway) = gateway.take() {
                            gateway.events_task.abort();
                        }

                        let _ = self.proxy.send_event(UserEvent::Exit);

                        break;
                    };

                    match action {
                        UserAction::Connect {
                            agent_id,
                            settings,
                        } => {
                            if active.is_some() || self.model.snapshot().opening_agent.is_some() {
                                continue;
                            }

                            let Some(client) = gateway.as_ref().map(|gateway| gateway.client.clone()) else {
                                self.model.push_error("broker is not connected");

                                continue;
                            };
                            let agent_name = self
                                .model
                                .snapshot()
                                .agents
                                .iter()
                                .find(|agent| agent.id == agent_id)
                                .map(|agent| agent.name.clone())
                                .unwrap_or_else(|| agent_id.clone());
                            let token = next_token;
                            next_token += 1;
                            self.model.set_opening_agent(Some(agent_id.clone()));

                            let opened = tokio::time::timeout(
                                Duration::from_secs(10),
                                client.open_session(SessionParams {
                                    agent: agent_id.clone(),
                                    settings: settings.clone(),
                                }),
                            )
                            .await;
                            let console_session = match opened {
                                Ok(Ok(session)) => session,
                                Ok(Err(error)) => {
                                    self.model.set_opening_agent(None);
                                    self.model.push_error(format!("failed to open session: {error}"));

                                    continue;
                                }
                                Err(_) => {
                                    self.model.set_opening_agent(None);
                                    self.model
                                        .push_error("timed out opening session on broker");

                                    continue;
                                }
                            };
                            let session = console_session.session().clone();
                            let (commands_tx, commands_rx) = unbounded_channel();
                            let (window_tx, window_rx) = tokio::sync::oneshot::channel();
                            let (width, height) = initial_window_size(session.settings.resolution);

                            if self
                                .proxy
                                .send_event(UserEvent::CreateWindow {
                                    token,
                                    title: format!("Nictus — {agent_name}"),
                                    width,
                                    height,
                                    commands: commands_tx.clone(),
                                    reply: window_tx,
                                })
                                .is_err()
                            {
                                self.model.set_opening_agent(None);
                                self.model.push_error("video window event loop is unavailable");

                                continue;
                            }

                            let window = match tokio::time::timeout(
                                Duration::from_secs(5),
                                window_rx,
                            )
                            .await
                            {
                                Ok(Ok(Ok(window))) => window,
                                Ok(Ok(Err(error))) => {
                                    self.model.set_opening_agent(None);
                                    self.model.push_error(format!("failed to create video window: {error}"));

                                    continue;
                                }
                                Ok(Err(_)) => {
                                    self.model.set_opening_agent(None);
                                    self.model.push_error("video window request was cancelled");
                                    let _ = self
                                        .proxy
                                        .send_event(UserEvent::CloseWindow { token });

                                    continue;
                                }
                                Err(_) => {
                                    self.model.set_opening_agent(None);
                                    self.model.push_error("timed out creating video window");
                                    let _ = self
                                        .proxy
                                        .send_event(UserEvent::CloseWindow { token });

                                    continue;
                                }
                            };

                            let nictus = Arc::clone(&self.nictus);
                            let model = Arc::clone(&self.model);
                            let events = session_events_tx.clone();
                            let window_for_thread = Arc::clone(&window);
                            let spawn = std::thread::Builder::new()
                                .name(format!("nictus-console-session-{token}"))
                                .spawn(move || {
                                    let runtime = match tokio::runtime::Builder::new_current_thread()
                                        .enable_all()
                                        .build()
                                    {
                                        Ok(runtime) => runtime,
                                        Err(error) => {
                                            let _ = events.send(SessionEnded {
                                                token,
                                                error: Some(format!(
                                                    "failed to create session runtime: {error}"
                                                )),
                                            });

                                            return;
                                        }
                                    };
                                    let context = SessionContext {
                                        token,
                                        nictus,
                                        console: console_session,
                                        window: window_for_thread,
                                        commands: commands_rx,
                                        model,
                                        events,
                                    };
                                    let _ = runtime.block_on(crate::session::run(context));
                                });

                            match spawn {
                                Ok(_) => {
                                    active = Some(ActiveSession {
                                        token,
                                        commands: commands_tx,
                                    });
                                    self.model.start_session(ActiveSessionView {
                                        session_id: session.id.clone(),
                                        agent_id: session.agent.clone(),
                                        agent_name: agent_name.clone(),
                                        settings: session.settings.clone(),
                                        state: MediaSessionState::New,
                                        stats: None,
                                    });
                                    self.model.add_session(GatewaySessionInfo {
                                        id: session.id.clone(),
                                        agent: session.agent.clone(),
                                        settings: session.settings.clone(),
                                    });
                                    self.model.push_message(format!(
                                        "opening session with {agent_name}"
                                    ));
                                }
                                Err(error) => {
                                    self.model.set_opening_agent(None);
                                    self.model.push_error(format!(
                                        "failed to spawn session worker: {error}"
                                    ));
                                    let _ = self.proxy.send_event(UserEvent::CloseWindow { token });
                                }
                            }
                        }
                        UserAction::Disconnect => {
                            if let Some(active) = &active {
                                let _ = active.commands.send(SessionCommand::Close);
                                self.model.push_message("disconnecting session");
                            }
                        }
                        UserAction::ToggleAudio => {
                            let enabled = !self.model.audio_enabled();
                            self.model.set_audio_enabled(enabled);

                            if let Some(active) = &active {
                                let _ = active
                                    .commands
                                    .send(SessionCommand::SetAudioEnabled(enabled));
                            }
                        }
                        UserAction::ToggleControl => {
                            let enabled = !self.model.control_enabled();
                            self.model.set_control_enabled(enabled);

                            if let Some(active) = &active {
                                let _ = active
                                    .commands
                                    .send(SessionCommand::SetControlEnabled(enabled));
                            }
                        }
                        UserAction::CycleEnhancement => {
                            let config = next_enhancement(self.model.enhancement_config());
                            self.model.set_enhancement_config(config);

                            if let Some(active) = &active {
                                let _ = active
                                    .commands
                                    .send(SessionCommand::SetEnhancement(config));
                            } else if !config.enabled {
                                self.model
                                    .set_enhancement_state(VideoEnhancementState::Disabled);
                            }
                        }
                        UserAction::Reconnect => {
                            if let Some(gateway) = gateway.take() {
                                gateway.events_task.abort();
                            }

                            self.model.set_broker_status(BrokerStatus::Connecting);
                            self.model.push_message("reconnecting to broker");
                            retry_at = Instant::now();
                        }
                        UserAction::Quit => {
                            if let Some(active) = &active {
                                let _ = active.commands.send(SessionCommand::Close);
                            }

                            if let Some(gateway) = gateway.take() {
                                gateway.events_task.abort();
                            }

                            if let Some(active) = &active {
                                let token = active.token;
                                let _ = tokio::time::timeout(Duration::from_secs(2), async {
                                    while let Some(ended) = session_events_rx.recv().await {
                                        if ended.token == token {
                                            break;
                                        }
                                    }
                                })
                                .await;
                                let _ = self.proxy.send_event(UserEvent::CloseWindow { token });
                            }

                            let _ = self.proxy.send_event(UserEvent::Exit);

                            break;
                        }
                    }
                }
                event = gateway_events_rx.recv() => {
                    let Some(event) = event else {
                        continue;
                    };

                    match event {
                        Ok(event) => self.apply_agent_event(event),
                        Err(error) => {
                            tracing::warn!(%error, "gateway event stream ended");
                            if let Some(gateway) = gateway.take() {
                                gateway.events_task.abort();
                            }
                            self.model
                                .set_broker_status(BrokerStatus::Disconnected(error.to_string()));
                            self.model.push_message("gateway connection lost");

                            if let Some(active) = &active {
                                let _ = active.commands.send(SessionCommand::Close);
                            }

                            retry_at = Instant::now() + Duration::from_secs(3);
                        }
                    }
                }
                ended = session_events_rx.recv() => {
                    let Some(ended) = ended else {
                        continue;
                    };
                    let is_current = active
                        .as_ref()
                        .is_some_and(|active| active.token == ended.token);

                    if is_current {
                        active = None;
                        let session_id = self
                            .model
                            .snapshot()
                            .active
                            .map(|active| active.session_id);
                        self.model.clear_session();

                        if let Some(session_id) = session_id {
                            self.model.remove_session(&session_id);
                        }
                    }

                    let _ = self
                        .proxy
                        .send_event(UserEvent::CloseWindow { token: ended.token });

                    if is_current {
                        match ended.error {
                            Some(error) => self.model.push_error(format!("session ended: {error}")),
                            None => self.model.push_message("session closed"),
                        }
                    }
                }
                _ = ticker.tick() => {
                    if gateway.is_some() || Instant::now() < retry_at {
                        continue;
                    }

                    self.model.set_broker_status(BrokerStatus::Connecting);
                    let attempt = tokio::time::timeout(Duration::from_secs(5), async {
                        let client = broker::connect(
                            &self.broker_url,
                            self.ca_certificate.as_deref(),
                        )
                        .await?;
                        let events = client.watch_events().await?;
                        let sessions = client.list_sessions().await.unwrap_or_default();

                        anyhow::Ok((client, events, sessions))
                    })
                    .await;

                    match attempt {
                        Ok(Ok((client, mut events, sessions))) => {
                            let tx = gateway_events_tx.clone();
                            let events_task = tokio::spawn(async move {
                                while let Some(event) = events.next().await {
                                    if tx.send(event).is_err() {
                                        return;
                                    }
                                }

                                let _ = tx.send(Err(GatewayFault::new(
                                    "gateway event stream closed",
                                )));
                            });
                            self.model.set_sessions(sessions);
                            self.model.set_broker_status(BrokerStatus::Connected);
                            self.model.push_message(format!(
                                "connected to {}",
                                self.broker_url
                            ));
                            gateway = Some(GatewayHandle {
                                client,
                                events_task,
                            });
                        }
                        Ok(Err(error)) => {
                            self.model
                                .set_broker_status(BrokerStatus::Disconnected(format!("{error:#}")));
                            tracing::warn!(%error, "failed to connect to broker");
                            retry_at = Instant::now() + Duration::from_secs(3);
                        }
                        Err(_) => {
                            self.model.set_broker_status(BrokerStatus::Disconnected(
                                "timed out connecting to broker".to_owned(),
                            ));
                            retry_at = Instant::now() + Duration::from_secs(3);
                        }
                    }
                }
            }
        }
    }

    fn apply_agent_event(&self, event: AgentEvent) {
        match event {
            AgentEvent::AgentList { agents } => self.model.replace_agents(agents),
            AgentEvent::AgentOnline { agent } | AgentEvent::AgentUpdated { agent } => {
                self.model.upsert_agent(agent);
            }
            AgentEvent::AgentOffline { agent, .. } => self.model.remove_agent(&agent),
            AgentEvent::SnapshotUpdated { .. } => {}
        }
    }
}

fn initial_window_size(resolution: VideoResolution) -> (u32, u32) {
    let width = f64::from(resolution.width.max(1));
    let height = f64::from(resolution.height.max(1));
    let scale = (1280.0 / width).min(720.0 / height).min(1.0);

    (
        ((width * scale).round() as u32).max(320),
        ((height * scale).round() as u32).max(180),
    )
}

fn next_enhancement(config: VideoEnhancementConfig) -> VideoEnhancementConfig {
    if !config.enabled {
        return VideoEnhancementConfig::enabled(VideoEnhancementQuality::Low);
    }

    match config.quality {
        VideoEnhancementQuality::Low => {
            VideoEnhancementConfig::enabled(VideoEnhancementQuality::Medium)
        }
        VideoEnhancementQuality::Medium => {
            VideoEnhancementConfig::enabled(VideoEnhancementQuality::High)
        }
        VideoEnhancementQuality::High => {
            VideoEnhancementConfig::enabled(VideoEnhancementQuality::Ultra)
        }
        VideoEnhancementQuality::Ultra => VideoEnhancementConfig::default(),
    }
}
