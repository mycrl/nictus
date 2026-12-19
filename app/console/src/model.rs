use std::collections::VecDeque;

use nictus_core::{
    receiver::{
        AudioPlaybackState, VideoEnhancementConfig, VideoEnhancementState, stats::ReceiverStats,
    },
    session::MediaSessionState,
};
use nictus_gateway::{Agent, SessionInfo, VideoSettings};
use parking_lot::Mutex;

const MESSAGE_LIMIT: usize = 8;
const DEFAULT_BITRATE_KBPS: u32 = 12_000;
const MIN_BITRATE_KBPS: u32 = 500;
const MAX_BITRATE_KBPS: u32 = 100_000;

/// Current connectivity of the console to the broker gateway.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BrokerStatus {
    /// The initial connection or a reconnect is in progress.
    Connecting,
    /// The gateway gRPC channel and event stream are active.
    Connected,
    /// The gateway connection is unavailable.
    Disconnected(String),
}

/// Rendering and transport view of the currently active session.
#[derive(Clone, Debug)]
pub struct ActiveSessionView {
    /// Broker-assigned session identifier.
    pub session_id: String,
    /// Agent receiving the session.
    pub agent_id: String,
    /// Human-readable agent name captured when connecting.
    pub agent_name: String,
    /// Selected video settings.
    pub settings: VideoSettings,
    /// Current WebRTC connection state.
    pub state: MediaSessionState,
    /// Latest normalized statistics snapshot.
    pub stats: Option<ReceiverStats>,
}

/// Immutable view of the console state used for one TUI frame.
#[derive(Clone, Debug)]
pub struct ModelSnapshot {
    /// Configured broker base URL.
    pub broker_url: String,
    /// Current gateway connectivity.
    pub broker_status: BrokerStatus,
    /// Online agents in broker order.
    pub agents: Vec<Agent>,
    /// Known active sessions reported by the broker or started locally.
    pub sessions: Vec<SessionInfo>,
    /// Selected agent index.
    pub selected_agent: usize,
    /// Selected codec index within the selected agent capabilities.
    pub selected_codec: usize,
    /// Selected resolution index within the selected agent capabilities.
    pub selected_resolution: usize,
    /// Selected frame-rate index within the selected agent capabilities.
    pub selected_fps: usize,
    /// Requested bitrate in kilobits per second.
    pub bitrate_kbps: u32,
    /// Agent currently waiting for session creation.
    pub opening_agent: Option<String>,
    /// Active session, if one exists.
    pub active: Option<ActiveSessionView>,
    /// Whether decoded audio playback is enabled.
    pub audio_enabled: bool,
    /// Runtime audio playback availability.
    pub audio_state: AudioPlaybackState,
    /// Whether remote control input is enabled.
    pub control_enabled: bool,
    /// Whether the remote host currently shows its pointer.
    pub host_cursor_visible: bool,
    /// Desired RTX Video enhancement configuration.
    pub enhancement_config: VideoEnhancementConfig,
    /// Runtime RTX Video enhancement availability.
    pub enhancement_state: VideoEnhancementState,
    /// Recent informational messages, oldest first.
    pub messages: VecDeque<String>,
}

impl ModelSnapshot {
    /// Returns the selected agent, if any.
    pub fn selected_agent(&self) -> Option<&Agent> {
        self.agents.get(self.selected_agent)
    }

    /// Returns the selected agent and settings clamped to its advertised
    /// capabilities.
    pub fn selected_settings(&self) -> Option<(Agent, VideoSettings)> {
        let agent = self.selected_agent()?.clone();
        let capabilities = &agent.capabilities;
        let codec = *capabilities.codecs.get(
            self.selected_codec
                .min(capabilities.codecs.len().saturating_sub(1)),
        )?;
        let resolution = *capabilities.resolutions.get(
            self.selected_resolution
                .min(capabilities.resolutions.len().saturating_sub(1)),
        )?;
        let fps = *capabilities.frame_rates.get(
            self.selected_fps
                .min(capabilities.frame_rates.len().saturating_sub(1)),
        )?;

        Some((
            agent,
            VideoSettings {
                codec,
                resolution,
                fps,
                bitrate_kbps: self.bitrate_kbps.clamp(MIN_BITRATE_KBPS, MAX_BITRATE_KBPS),
            },
        ))
    }

    /// Returns whether a broker-reported or local session occupies one agent.
    pub fn agent_busy(&self, agent_id: &str) -> bool {
        self.sessions
            .iter()
            .any(|session| session.agent == agent_id)
            || self
                .active
                .as_ref()
                .is_some_and(|session| session.agent_id == agent_id)
            || self.opening_agent.as_deref() == Some(agent_id)
    }
}

struct ModelInner {
    broker_url: String,
    broker_status: BrokerStatus,
    agents: Vec<Agent>,
    sessions: Vec<SessionInfo>,
    selected_agent: usize,
    selected_codec: usize,
    selected_resolution: usize,
    selected_fps: usize,
    bitrate_kbps: u32,
    opening_agent: Option<String>,
    active: Option<ActiveSessionView>,
    audio_enabled: bool,
    audio_state: AudioPlaybackState,
    control_enabled: bool,
    host_cursor_visible: bool,
    enhancement_config: VideoEnhancementConfig,
    enhancement_state: VideoEnhancementState,
    messages: VecDeque<String>,
}

impl ModelInner {
    fn normalize(&mut self) {
        if self.agents.is_empty() {
            self.selected_agent = 0;
            self.selected_codec = 0;
            self.selected_resolution = 0;
            self.selected_fps = 0;

            return;
        }

        self.selected_agent = self.selected_agent.min(self.agents.len() - 1);
        let capabilities = &self.agents[self.selected_agent].capabilities;
        self.selected_codec = self
            .selected_codec
            .min(capabilities.codecs.len().saturating_sub(1));
        self.selected_resolution = self
            .selected_resolution
            .min(capabilities.resolutions.len().saturating_sub(1));
        self.selected_fps = self
            .selected_fps
            .min(capabilities.frame_rates.len().saturating_sub(1));
        self.bitrate_kbps = self.bitrate_kbps.clamp(MIN_BITRATE_KBPS, MAX_BITRATE_KBPS);
    }

    fn snapshot(&self) -> ModelSnapshot {
        ModelSnapshot {
            broker_url: self.broker_url.clone(),
            broker_status: self.broker_status.clone(),
            agents: self.agents.clone(),
            sessions: self.sessions.clone(),
            selected_agent: self.selected_agent,
            selected_codec: self.selected_codec,
            selected_resolution: self.selected_resolution,
            selected_fps: self.selected_fps,
            bitrate_kbps: self.bitrate_kbps,
            opening_agent: self.opening_agent.clone(),
            active: self.active.clone(),
            audio_enabled: self.audio_enabled,
            audio_state: self.audio_state,
            control_enabled: self.control_enabled,
            host_cursor_visible: self.host_cursor_visible,
            enhancement_config: self.enhancement_config,
            enhancement_state: self.enhancement_state,
            messages: self.messages.clone(),
        }
    }

    fn push_message(&mut self, message: String) {
        tracing::info!(message = %message, "console status");

        if self.messages.len() == MESSAGE_LIMIT {
            self.messages.pop_front();
        }

        self.messages.push_back(message);
    }
}

/// Thread-safe console model shared by the TUI, controller, and sessions.
pub struct Model {
    inner: Mutex<ModelInner>,
}

impl Model {
    /// Creates an empty model for one broker URL.
    pub fn new(broker_url: String) -> Self {
        Self {
            inner: Mutex::new(ModelInner {
                broker_url,
                broker_status: BrokerStatus::Connecting,
                agents: Vec::new(),
                sessions: Vec::new(),
                selected_agent: 0,
                selected_codec: 0,
                selected_resolution: 0,
                selected_fps: 0,
                bitrate_kbps: DEFAULT_BITRATE_KBPS,
                opening_agent: None,
                active: None,
                audio_enabled: false,
                audio_state: AudioPlaybackState::Disabled,
                control_enabled: false,
                host_cursor_visible: true,
                enhancement_config: VideoEnhancementConfig::default(),
                enhancement_state: VideoEnhancementState::Disabled,
                messages: VecDeque::new(),
            }),
        }
    }

    /// Returns one consistent snapshot for rendering.
    pub fn snapshot(&self) -> ModelSnapshot {
        let mut inner = self.inner.lock();
        inner.normalize();
        inner.snapshot()
    }

    /// Updates the gateway connection state.
    pub fn set_broker_status(&self, status: BrokerStatus) {
        let mut inner = self.inner.lock();
        inner.broker_status = status;
    }

    /// Replaces the full agent list while preserving the selected agent ID when
    /// possible.
    pub fn replace_agents(&self, agents: Vec<Agent>) {
        let mut inner = self.inner.lock();
        let selected_id = inner
            .agents
            .get(inner.selected_agent)
            .map(|agent| agent.id.clone());
        inner.agents = agents;

        if let Some(selected_id) = selected_id
            && let Some(index) = inner
                .agents
                .iter()
                .position(|agent| agent.id == selected_id)
        {
            inner.selected_agent = index;
        }

        inner.normalize();
    }

    /// Inserts or updates one agent.
    pub fn upsert_agent(&self, agent: Agent) {
        let mut inner = self.inner.lock();

        if let Some(existing) = inner
            .agents
            .iter_mut()
            .find(|existing| existing.id == agent.id)
        {
            *existing = agent;
        } else {
            inner.agents.push(agent);
            inner
                .agents
                .sort_by(|left, right| left.name.cmp(&right.name));
        }

        inner.normalize();
    }

    /// Removes one offline agent.
    pub fn remove_agent(&self, agent_id: &str) {
        let mut inner = self.inner.lock();
        inner.agents.retain(|agent| agent.id != agent_id);
        inner.normalize();
    }

    /// Replaces the known active-session list.
    pub fn set_sessions(&self, sessions: Vec<SessionInfo>) {
        self.inner.lock().sessions = sessions;
    }

    /// Adds one locally opened session to the occupancy list.
    pub fn add_session(&self, session: SessionInfo) {
        let mut inner = self.inner.lock();
        inner.sessions.retain(|existing| existing.id != session.id);
        inner.sessions.push(session);
    }

    /// Removes one finished session from the occupancy list.
    pub fn remove_session(&self, session_id: &str) {
        self.inner
            .lock()
            .sessions
            .retain(|existing| existing.id != session_id);
    }

    /// Selects the previous agent.
    pub fn select_previous_agent(&self) {
        let mut inner = self.inner.lock();

        if inner.agents.is_empty() {
            return;
        }

        inner.selected_agent = if inner.selected_agent == 0 {
            inner.agents.len() - 1
        } else {
            inner.selected_agent - 1
        };
        inner.selected_codec = 0;
        inner.selected_resolution = 0;
        inner.selected_fps = 0;
    }

    /// Selects the next agent.
    pub fn select_next_agent(&self) {
        let mut inner = self.inner.lock();

        if inner.agents.is_empty() {
            return;
        }

        inner.selected_agent = (inner.selected_agent + 1) % inner.agents.len();
        inner.selected_codec = 0;
        inner.selected_resolution = 0;
        inner.selected_fps = 0;
    }

    /// Cycles the codec selected for the next session.
    pub fn cycle_codec(&self) {
        let mut inner = self.inner.lock();

        if let Some(agent) = inner.agents.get(inner.selected_agent)
            && !agent.capabilities.codecs.is_empty()
        {
            inner.selected_codec = (inner.selected_codec + 1) % agent.capabilities.codecs.len();
        }
    }

    /// Cycles the resolution selected for the next session.
    pub fn cycle_resolution(&self) {
        let mut inner = self.inner.lock();

        if let Some(agent) = inner.agents.get(inner.selected_agent)
            && !agent.capabilities.resolutions.is_empty()
        {
            inner.selected_resolution =
                (inner.selected_resolution + 1) % agent.capabilities.resolutions.len();
        }
    }

    /// Cycles the frame rate selected for the next session.
    pub fn cycle_fps(&self) {
        let mut inner = self.inner.lock();

        if let Some(agent) = inner.agents.get(inner.selected_agent)
            && !agent.capabilities.frame_rates.is_empty()
        {
            inner.selected_fps = (inner.selected_fps + 1) % agent.capabilities.frame_rates.len();
        }
    }

    /// Adjusts the requested bitrate by a signed number of kilobits per second.
    pub fn adjust_bitrate(&self, delta_kbps: i32) {
        let mut inner = self.inner.lock();
        let current = i64::from(inner.bitrate_kbps);
        inner.bitrate_kbps = (current + i64::from(delta_kbps))
            .clamp(i64::from(MIN_BITRATE_KBPS), i64::from(MAX_BITRATE_KBPS))
            as u32;
    }

    /// Marks one agent as waiting for session creation.
    pub fn set_opening_agent(&self, agent_id: Option<String>) {
        self.inner.lock().opening_agent = agent_id;
    }

    /// Installs the newly created active session view.
    pub fn start_session(&self, active: ActiveSessionView) {
        let mut inner = self.inner.lock();
        inner.opening_agent = None;
        inner.active = Some(active);
        inner.enhancement_state = if inner.enhancement_config.enabled {
            inner.enhancement_state
        } else {
            VideoEnhancementState::Disabled
        };
    }

    /// Updates the active WebRTC state.
    pub fn set_session_state(&self, state: MediaSessionState) {
        if let Some(active) = &mut self.inner.lock().active {
            active.state = state;
        }
    }

    /// Updates the active session statistics.
    pub fn set_session_stats(&self, stats: ReceiverStats) {
        if let Some(active) = &mut self.inner.lock().active {
            active.stats = Some(stats);
        }
    }

    /// Clears the active session view.
    pub fn clear_session(&self) {
        let mut inner = self.inner.lock();
        inner.active = None;
        inner.opening_agent = None;
        inner.audio_state = AudioPlaybackState::Disabled;
        inner.enhancement_state = VideoEnhancementState::Disabled;
        inner.host_cursor_visible = true;
    }

    /// Reads whether audio playback is requested.
    pub fn audio_enabled(&self) -> bool {
        self.inner.lock().audio_enabled
    }

    /// Sets whether audio playback is requested.
    pub fn set_audio_enabled(&self, enabled: bool) {
        self.inner.lock().audio_enabled = enabled;
    }

    /// Updates the runtime audio playback state.
    pub fn set_audio_state(&self, state: AudioPlaybackState) {
        self.inner.lock().audio_state = state;
    }

    /// Reads whether remote control is requested.
    pub fn control_enabled(&self) -> bool {
        self.inner.lock().control_enabled
    }

    /// Sets whether remote control is requested.
    pub fn set_control_enabled(&self, enabled: bool) {
        self.inner.lock().control_enabled = enabled;
    }

    /// Updates whether the remote host pointer is visible.
    pub fn set_host_cursor_visible(&self, visible: bool) {
        self.inner.lock().host_cursor_visible = visible;
    }

    /// Reads the desired enhancement configuration.
    pub fn enhancement_config(&self) -> VideoEnhancementConfig {
        self.inner.lock().enhancement_config
    }

    /// Updates the desired enhancement configuration.
    pub fn set_enhancement_config(&self, config: VideoEnhancementConfig) {
        self.inner.lock().enhancement_config = config;
    }

    /// Updates the runtime enhancement state.
    pub fn set_enhancement_state(&self, state: VideoEnhancementState) {
        self.inner.lock().enhancement_state = state;
    }

    /// Records one informational message.
    pub fn push_message(&self, message: impl Into<String>) {
        self.inner.lock().push_message(message.into());
    }

    /// Records and displays one failure.
    pub fn push_error(&self, message: impl Into<String>) {
        let message = message.into();
        tracing::warn!(message = %message, "console error");

        let mut inner = self.inner.lock();
        inner.push_message(format!("error: {message}"));
    }
}
