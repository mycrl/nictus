use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};

use nictus_gateway::{
    self, Agent, AgentEvent, AgentGame, AgentOfflineReason, AgentRegistration, GatewayFault,
    RTCIceServer, Session, SessionInfo, SessionParams, SessionTarget, VideoCapabilities,
    async_trait, broker::AgentTransport,
};

use parking_lot::RwLock;
use tokio::sync::mpsc::UnboundedSender;
use uuid::Uuid;

struct AgentEntry {
    name: String,
    desktop: Option<VideoCapabilities>,
    games: Vec<AgentGame>,
    last_seen: Instant,
    transport: Option<AgentTransport>,
}

struct ConsoleEntry {
    output: UnboundedSender<AgentEvent>,
}

#[derive(Default)]
struct Registry {
    agents: HashMap<String, AgentEntry>,
    consoles: HashMap<u64, ConsoleEntry>,
    sessions: HashMap<String, Session>,
}

/// In-memory gateway and streaming backend.
pub struct Service {
    registry: Arc<RwLock<Registry>>,
    ice_servers: Arc<[RTCIceServer]>,
    agent_timeout: Duration,
}

impl Service {
    /// Creates an empty backend.
    pub fn new(ice_servers: Vec<RTCIceServer>, agent_timeout: Duration) -> Self {
        Self {
            registry: Arc::new(RwLock::new(Registry::default())),
            ice_servers: ice_servers.into(),
            agent_timeout,
        }
    }

    fn validate_capabilities(
        target: &str,
        capabilities: &VideoCapabilities,
    ) -> Result<(), GatewayFault> {
        if capabilities.codecs.is_empty() {
            return Err(GatewayFault::new(format!(
                "{target} requires at least one encoder codec"
            )));
        }

        if capabilities.resolutions.is_empty() {
            return Err(GatewayFault::new(format!(
                "{target} requires at least one output resolution"
            )));
        }

        if capabilities.frame_rates.is_empty() {
            return Err(GatewayFault::new(format!(
                "{target} requires at least one frame rate"
            )));
        }

        Ok(())
    }

    fn public_agent(id: &str, agent: &AgentEntry, active_session: Option<SessionInfo>) -> Agent {
        Agent {
            id: id.to_owned(),
            name: agent.name.clone(),
            desktop: agent.desktop.clone(),
            games: agent.games.clone(),
            active_session,
        }
    }

    fn broadcast(&self, event: AgentEvent) {
        let registry = self.registry.read();
        for console in registry.consoles.values() {
            let _ = console.output.send(event.clone());
        }
    }
}

#[async_trait]
impl nictus_gateway::broker::Service for Service {
    async fn register(
        &self,
        name: String,
        registration: AgentRegistration,
    ) -> Result<String, GatewayFault> {
        if name.trim().is_empty() {
            return Err(GatewayFault::new("agent name must not be empty"));
        }

        if registration.desktop.is_none() && registration.games.is_empty() {
            return Err(GatewayFault::new(
                "at least desktop capture or one agent game is required",
            ));
        }

        if let Some(desktop) = registration.desktop.as_ref() {
            Self::validate_capabilities("desktop", desktop)?;
        }

        let mut game_ids = HashSet::new();
        for game in &registration.games {
            if game.id.trim().is_empty() {
                return Err(GatewayFault::new("agent game identifier must not be empty"));
            }

            if game.name.trim().is_empty() {
                return Err(GatewayFault::new("agent game name must not be empty"));
            }

            if !game_ids.insert(game.id.as_str()) {
                return Err(GatewayFault::new(format!(
                    "duplicate agent game identifier '{}'",
                    game.id
                )));
            }

            Self::validate_capabilities(&format!("game '{}'", game.id), &game.capabilities)?;
        }

        let agent_id = Uuid::new_v4().to_string();
        self.registry.write().agents.insert(
            agent_id.clone(),
            AgentEntry {
                name,
                desktop: registration.desktop,
                games: registration.games,
                last_seen: Instant::now(),
                transport: None,
            },
        );

        Ok(agent_id)
    }

    async fn send_heartbeat(&self, agent: String) -> Result<(), GatewayFault> {
        let mut registry = self.registry.write();
        let entry = registry
            .agents
            .get_mut(&agent)
            .ok_or_else(|| GatewayFault::new("agent not found"))?;

        entry.last_seen = Instant::now();

        Ok(())
    }

    async fn list_agents(&self) -> Result<Vec<Agent>, GatewayFault> {
        let registry = self.registry.read();
        let mut agents = registry
            .agents
            .iter()
            .filter(|(_, agent)| agent.transport.is_some())
            .map(|(id, agent)| {
                let active_session = registry
                    .sessions
                    .values()
                    .find(|session| session.agent == *id)
                    .map(SessionInfo::from);

                Self::public_agent(id, agent, active_session)
            })
            .collect::<Vec<_>>();

        agents.sort_by(|left, right| left.name.cmp(&right.name));

        Ok(agents)
    }

    async fn list_sessions(&self) -> Result<Vec<SessionInfo>, GatewayFault> {
        let registry = self.registry.read();
        let mut sessions = registry
            .sessions
            .values()
            .map(SessionInfo::from)
            .collect::<Vec<_>>();

        sessions.sort_by(|left, right| left.id.cmp(&right.id));

        Ok(sessions)
    }

    async fn attach_agent(
        &self,
        agent: String,
        transport: AgentTransport,
    ) -> Result<(), GatewayFault> {
        let public = {
            let mut registry = self.registry.write();
            let entry = registry
                .agents
                .get_mut(&agent)
                .ok_or_else(|| GatewayFault::new("agent not found"))?;

            entry.transport = Some(transport);

            Self::public_agent(&agent, entry, None)
        };

        self.broadcast(AgentEvent::AgentOnline { agent: public });

        Ok(())
    }

    async fn detach_agent(&self, agent: &str) {
        let agent_removed = {
            let mut registry = self.registry.write();
            let agent_removed = registry.agents.remove(agent).is_some();
            registry
                .sessions
                .retain(|_, session| session.agent != agent);

            agent_removed
        };

        if agent_removed {
            self.broadcast(AgentEvent::AgentOffline {
                agent: agent.to_owned(),
                reason: AgentOfflineReason::Disconnected,
            });
        }
    }

    async fn attach_console(
        &self,
        id: u64,
        output: UnboundedSender<AgentEvent>,
    ) -> Result<(), GatewayFault> {
        self.registry
            .write()
            .consoles
            .insert(id, ConsoleEntry { output });

        Ok(())
    }

    async fn detach_console(&self, id: u64) {
        self.registry.write().consoles.remove(&id);
    }

    async fn open_session(
        &self,
        params: SessionParams,
    ) -> Result<(Session, AgentTransport), GatewayFault> {
        {
            if params.settings.fps == 0 {
                return Err(GatewayFault::new("frame rate must be greater than zero"));
            }

            if params.settings.bitrate_kbps == 0 {
                return Err(GatewayFault::new("bitrate must be greater than zero"));
            }

            if params.settings.resolution.width == 0 || params.settings.resolution.height == 0 {
                return Err(GatewayFault::new("resolution must be greater than zero"));
            }
        }

        let (session, transport, public_agent) = {
            let mut registry = self.registry.write();
            let agent = registry
                .agents
                .get(&params.agent)
                .ok_or_else(|| GatewayFault::new("agent not found"))?;

            let transport = agent
                .transport
                .clone()
                .ok_or_else(|| GatewayFault::new("agent transport is not attached"))?;

            let capabilities = match &params.target {
                SessionTarget::Desktop => agent.desktop.as_ref().ok_or_else(|| {
                    GatewayFault::new("desktop streaming is not exposed by this agent")
                })?,
                SessionTarget::Game(game) => agent
                    .games
                    .iter()
                    .find(|candidate| candidate.id == *game)
                    .map(|game| &game.capabilities)
                    .ok_or_else(|| {
                        GatewayFault::new("session game is not exposed by this agent")
                    })?,
            };

            if registry
                .sessions
                .values()
                .any(|session| session.agent == params.agent)
            {
                return Err(GatewayFault::new("agent already has an active session"));
            }

            if !capabilities.codecs.contains(&params.settings.codec) {
                return Err(GatewayFault::new(
                    "codec is not supported by the selected target",
                ));
            }

            if !capabilities
                .resolutions
                .contains(&params.settings.resolution)
            {
                return Err(GatewayFault::new(
                    "resolution is not supported by the selected target",
                ));
            }

            if !capabilities.frame_rates.contains(&params.settings.fps) {
                return Err(GatewayFault::new(
                    "frame rate is not supported by the selected target",
                ));
            }

            let session = Session {
                id: Uuid::new_v4().to_string(),
                agent: params.agent.clone(),
                target: params.target,
                settings: params.settings,
                ice_servers: self.ice_servers.to_vec(),
            };

            registry
                .sessions
                .insert(session.id.clone(), session.clone());

            let public_agent = Self::public_agent(
                &params.agent,
                registry
                    .agents
                    .get(&params.agent)
                    .expect("agent remains registered while opening a session"),
                Some(SessionInfo::from(&session)),
            );

            (session, transport, public_agent)
        };

        self.broadcast(AgentEvent::AgentUpdated {
            agent: public_agent,
        });

        Ok((session, transport))
    }

    async fn session_finished(&self, session: &str) {
        let public_agent = {
            let mut registry = self.registry.write();
            let Some(removed) = registry.sessions.remove(session) else {
                return;
            };

            registry
                .agents
                .get(&removed.agent)
                .map(|agent| Self::public_agent(&removed.agent, agent, None))
        };

        if let Some(agent) = public_agent {
            self.broadcast(AgentEvent::AgentUpdated { agent });
        }
    }

    fn maintain(&self) {
        let expired = {
            let mut registry = self.registry.write();
            let expired = registry
                .agents
                .iter()
                .filter(|(_, agent)| agent.last_seen.elapsed() >= self.agent_timeout)
                .map(|(id, _)| id.clone())
                .collect::<Vec<_>>();

            for id in &expired {
                registry.agents.remove(id);
            }

            registry
                .sessions
                .retain(|_, session| !expired.contains(&session.agent));

            expired
        };

        for agent in expired {
            self.broadcast(AgentEvent::AgentOffline {
                agent,
                reason: AgentOfflineReason::HeartbeatTimeout,
            });
        }
    }
}
