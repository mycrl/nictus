use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use nictus_gateway::{
    self, Agent, AgentEvent, AgentOfflineReason, GatewayFault, RTCIceServer, Session, SessionInfo,
    SessionParams, Snapshot, VideoCapabilities, async_trait, broker::AgentTransport,
};

use parking_lot::RwLock;
use tokio::sync::mpsc::UnboundedSender;
use uuid::Uuid;

struct AgentEntry {
    name: String,
    capabilities: VideoCapabilities,
    last_seen: Instant,
    snapshot: Option<Vec<u8>>,
    snapshot_revision: u64,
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

    fn public_agent(id: &str, agent: &AgentEntry) -> Agent {
        Agent {
            id: id.to_owned(),
            name: agent.name.clone(),
            capabilities: agent.capabilities.clone(),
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
        capabilities: VideoCapabilities,
    ) -> Result<String, GatewayFault> {
        if name.trim().is_empty() {
            return Err(GatewayFault::new("agent name must not be empty"));
        }

        if capabilities.codecs.is_empty() {
            return Err(GatewayFault::new("at least one encoder codec is required"));
        }

        if capabilities.resolutions.is_empty() {
            return Err(GatewayFault::new(
                "at least one output resolution is required",
            ));
        }

        if capabilities.frame_rates.is_empty() {
            return Err(GatewayFault::new("at least one frame rate is required"));
        }

        let agent_id = Uuid::new_v4().to_string();
        self.registry.write().agents.insert(
            agent_id.clone(),
            AgentEntry {
                name,
                capabilities,
                last_seen: Instant::now(),
                snapshot: None,
                snapshot_revision: 0,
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

    /// Returns the latest cached preview for one agent.
    async fn get_snapshot(&self, agent: &str) -> Option<Snapshot> {
        self.registry.read().agents.get(agent).and_then(|agent| {
            agent.snapshot.as_ref().map(|jpeg| Snapshot {
                jpeg: jpeg.clone(),
                revision: agent.snapshot_revision,
            })
        })
    }

    /// Stores one uploaded preview and returns its new revision.
    async fn set_snapshot(&self, agent: &str, jpeg: Vec<u8>) -> Option<u64> {
        let revision = {
            let mut registry = self.registry.write();
            let entry = registry.agents.get_mut(agent)?;
            entry.last_seen = Instant::now();
            entry.snapshot = Some(jpeg);
            entry.snapshot_revision += 1;
            entry.snapshot_revision
        };

        self.broadcast(AgentEvent::SnapshotUpdated {
            agent: agent.to_owned(),
            revision,
        });

        Some(revision)
    }

    async fn list_agents(&self) -> Result<Vec<Agent>, GatewayFault> {
        let registry = self.registry.read();
        let mut agents = registry
            .agents
            .iter()
            .filter(|(_, agent)| agent.transport.is_some())
            .map(|(id, agent)| Self::public_agent(id, agent))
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

            Self::public_agent(&agent, entry)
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

        let mut registry = self.registry.write();
        let agent = registry
            .agents
            .get(&params.agent)
            .ok_or_else(|| GatewayFault::new("agent not found"))?;

        let transport = agent
            .transport
            .clone()
            .ok_or_else(|| GatewayFault::new("agent transport is not attached"))?;

        if registry
            .sessions
            .values()
            .any(|session| session.agent == params.agent)
        {
            return Err(GatewayFault::new("agent already has an active session"));
        }

        if !agent.capabilities.codecs.contains(&params.settings.codec) {
            return Err(GatewayFault::new("codec is not supported by this agent"));
        }

        if !agent
            .capabilities
            .resolutions
            .contains(&params.settings.resolution)
        {
            return Err(GatewayFault::new(
                "resolution is not supported by this agent",
            ));
        }

        if !agent
            .capabilities
            .frame_rates
            .contains(&params.settings.fps)
        {
            return Err(GatewayFault::new(
                "frame rate is not supported by this agent",
            ));
        }

        let session = Session {
            id: Uuid::new_v4().to_string(),
            agent: params.agent.clone(),
            settings: params.settings,
            ice_servers: self.ice_servers.to_vec(),
        };

        registry
            .sessions
            .insert(session.id.clone(), session.clone());

        Ok((session, transport))
    }

    async fn session_finished(&self, session: &str) {
        self.registry.write().sessions.remove(session);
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
