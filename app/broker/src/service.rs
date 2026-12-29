use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use nictus_gateway::{
    Agent, AgentEvent, AgentState, AgentStatusCode, OpenedSession, RTCIceServer, SessionOptions,
    SessionParams, SystemStatus, YamuxTransport, async_trait,
};

use parking_lot::RwLock;
use tokio::sync::mpsc::UnboundedSender;
use uuid::Uuid;

struct AgentEntry {
    agent: Agent,
    state: AgentState,
    last_seen: Instant,
    transport: YamuxTransport,
}

#[derive(Default)]
struct Registry {
    agents: HashMap<String, AgentEntry>,
    consoles: HashMap<u64, UnboundedSender<AgentEvent>>,
    sessions: HashMap<String, String>,
}

/// In-memory registry and session coordinator for connected Agents and Consoles.
///
/// Agent metadata, transport ownership, Console subscriptions, and session
/// reservations are all updated under one registry lock. This keeps the
/// one-session-per-Agent rule and snapshot delivery consistent during races.
pub struct Service {
    registry: RwLock<Registry>,
    ice_server: Option<RTCIceServer>,
    agent_timeout: Duration,
}

impl Service {
    /// Creates an empty Broker service using the supplied ICE and timeout policy.
    pub fn new(ice_server: Option<RTCIceServer>, agent_timeout: Duration) -> Self {
        Self {
            registry: RwLock::new(Registry::default()),
            ice_server,
            agent_timeout,
        }
    }

    /// Sends one Agent state snapshot to every subscribed Console.
    fn broadcast(registry: &Registry, event: AgentEvent) {
        for output in registry.consoles.values() {
            let _ = output.send(event.clone());
        }
    }
}

#[async_trait]
impl nictus_gateway::broker::Service for Service {
    type Error = String;

    async fn register(&self, agent: Agent, transport: YamuxTransport) -> Result<(), Self::Error> {
        if agent.id.trim().is_empty() {
            return Err("agent identifier must not be empty".to_owned());
        }

        if agent.name.trim().is_empty() {
            return Err("agent name must not be empty".to_owned());
        }

        for source in &agent.sources {
            if source.id.trim().is_empty() {
                return Err("capture source identifier must not be empty".to_owned());
            }

            if source.name.trim().is_empty() {
                return Err(format!(
                    "capture source `{}` name must not be empty",
                    source.id
                ));
            }

            let capabilities = &source.capabilities;

            if capabilities.codecs.is_empty() {
                return Err(format!(
                    "capture source `{}` must advertise at least one codec",
                    source.id
                ));
            }

            if capabilities.resolutions.is_empty()
                || capabilities
                    .resolutions
                    .iter()
                    .any(|resolution| resolution.width == 0 || resolution.height == 0)
            {
                return Err(format!(
                    "capture source `{}` must advertise positive resolutions",
                    source.id
                ));
            }

            if capabilities.frame_rates.is_empty() || capabilities.frame_rates.contains(&0) {
                return Err(format!(
                    "capture source `{}` must advertise positive frame rates",
                    source.id
                ));
            }

            if capabilities.bitrate_kbps.is_empty() || capabilities.bitrate_kbps.contains(&0) {
                return Err(format!(
                    "capture source `{}` must advertise positive bitrates",
                    source.id
                ));
            }
        }

        let mut registry = self.registry.write();

        if registry.agents.contains_key(&agent.id) {
            return Err(format!("agent `{}` is already registered", agent.id));
        }

        let agent_id = agent.id.clone();
        let state = AgentState {
            system_status: SystemStatus::Unspecified,
            status_code: AgentStatusCode::Available,
        };

        registry.agents.insert(
            agent_id.clone(),
            AgentEntry {
                agent,
                state: state.clone(),
                last_seen: Instant::now(),
                transport,
            },
        );
        Self::broadcast(&registry, AgentEvent { agent_id, state });

        Ok(())
    }

    async fn send_heartbeat(&self, agent: &str, state: SystemStatus) -> Result<(), Self::Error> {
        let mut registry = self.registry.write();
        let entry = registry
            .agents
            .get_mut(agent)
            .ok_or_else(|| format!("agent `{agent}` is not registered"))?;

        entry.last_seen = Instant::now();

        let changed = entry.state.system_status != state;

        entry.state.system_status = state;

        if changed {
            let event = AgentEvent {
                agent_id: agent.to_owned(),
                state: entry.state.clone(),
            };

            Self::broadcast(&registry, event);
        }

        Ok(())
    }

    async fn list_agents(&self) -> Result<Vec<Agent>, Self::Error> {
        let registry = self.registry.read();
        let mut agents = registry
            .agents
            .values()
            .map(|entry| entry.agent.clone())
            .collect::<Vec<_>>();

        agents.sort_by(|left, right| {
            left.name
                .cmp(&right.name)
                .then_with(|| left.id.cmp(&right.id))
        });

        Ok(agents)
    }

    async fn detach_agent(&self, agent: &str) {
        let mut registry = self.registry.write();

        if registry.agents.remove(agent).is_none() {
            return;
        }

        registry.sessions.retain(|_, agent_id| agent_id != agent);

        Self::broadcast(
            &registry,
            AgentEvent {
                agent_id: agent.to_owned(),
                state: AgentState::default(),
            },
        );
    }

    async fn subscribe_agent(
        &self,
        id: u64,
        output: UnboundedSender<AgentEvent>,
    ) -> Result<Vec<AgentEvent>, Self::Error> {
        let mut registry = self.registry.write();
        let mut states = registry
            .agents
            .iter()
            .map(|(agent_id, entry)| AgentEvent {
                agent_id: agent_id.clone(),
                state: entry.state.clone(),
            })
            .collect::<Vec<_>>();

        states.sort_by(|left, right| left.agent_id.cmp(&right.agent_id));
        registry.consoles.insert(id, output);

        Ok(states)
    }

    async fn detach_console(&self, id: u64) {
        self.registry.write().consoles.remove(&id);
    }

    async fn open_session(&self, params: SessionParams) -> Result<OpenedSession, Self::Error> {
        let mut registry = self.registry.write();

        let agent = registry
            .agents
            .get(&params.agent_id)
            .ok_or_else(|| format!("agent `{}` is not registered", params.agent_id))?;

        let source = agent
            .agent
            .sources
            .iter()
            .find(|source| source.id == params.source_id)
            .ok_or_else(|| format!("capture source `{}` is not available", params.source_id))?;
        let capabilities = &source.capabilities;

        if !capabilities.codecs.contains(&params.codec) {
            return Err(format!(
                "codec `{:?}` is not supported by capture source `{}`",
                params.codec, params.source_id
            ));
        }

        if !capabilities.resolutions.contains(&params.resolution) {
            return Err(format!(
                "resolution {}x{} is not supported by capture source `{}`",
                params.resolution.width, params.resolution.height, params.source_id
            ));
        }

        if !capabilities.frame_rates.contains(&params.frame_rate) {
            return Err(format!(
                "frame rate {} is not supported by capture source `{}`",
                params.frame_rate, params.source_id
            ));
        }

        if !capabilities.bitrate_kbps.contains(&params.bitrate_kbps) {
            return Err(format!(
                "bitrate {} kbps is not supported by capture source `{}`",
                params.bitrate_kbps, params.source_id
            ));
        }

        if registry
            .sessions
            .values()
            .any(|agent_id| agent_id == &params.agent_id)
        {
            return Err(format!(
                "agent `{}` already has an active session",
                params.agent_id
            ));
        }

        let transport = agent.transport.clone();
        let id = Uuid::new_v4().to_string();
        let session = SessionOptions {
            agent_id: params.agent_id.clone(),
            source_id: params.source_id,
            codec: params.codec,
            resolution: params.resolution,
            frame_rate: params.frame_rate,
            min_bitrate_kbps: params.min_bitrate_kbps,
            bitrate_kbps: params.bitrate_kbps,
            max_bitrate_kbps: params.max_bitrate_kbps,
            ice_server: self.ice_server.clone(),
        };

        let entry = registry
            .agents
            .get_mut(&params.agent_id)
            .expect("the selected agent remains registered under the registry lock");

        entry.state.status_code = AgentStatusCode::Occupied;
        let event = AgentEvent {
            agent_id: params.agent_id.clone(),
            state: entry.state.clone(),
        };

        registry
            .sessions
            .insert(id.clone(), params.agent_id.clone());
        Self::broadcast(&registry, event);

        Ok(OpenedSession {
            id,
            session,
            transport,
        })
    }

    async fn session_finished(&self, session: &str) {
        let mut registry = self.registry.write();
        let Some(agent_id) = registry.sessions.remove(session) else {
            return;
        };

        let Some(entry) = registry.agents.get_mut(&agent_id) else {
            return;
        };

        entry.state.status_code = AgentStatusCode::Available;
        let event = AgentEvent {
            agent_id,
            state: entry.state.clone(),
        };

        Self::broadcast(&registry, event);
    }

    fn maintain(&self) {
        let mut registry = self.registry.write();
        let expired = registry
            .agents
            .iter()
            .filter(|(_, entry)| entry.last_seen.elapsed() >= self.agent_timeout)
            .map(|(agent_id, _)| agent_id.clone())
            .collect::<Vec<_>>();

        if expired.is_empty() {
            return;
        }

        for agent_id in &expired {
            registry.agents.remove(agent_id);
        }

        registry
            .sessions
            .retain(|_, agent_id| !expired.contains(agent_id));

        for agent_id in expired {
            Self::broadcast(
                &registry,
                AgentEvent {
                    agent_id,
                    state: AgentState::default(),
                },
            );
        }
    }
}
