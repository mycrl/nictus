//! Shared media-session metadata and signaling contracts.
//!
//! Sender and receiver implementations live in [`crate::sender`] and
//! [`crate::receiver`]. Applications use the types in this module to exchange
//! transport-neutral session descriptions with either implementation.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{
    cxx::streamer::PeerConnectionState,
    rtc::{
        VideoSettings as StreamerVideoSettings,
        connection::{RTCIceServer, RTCPeerConnection},
        description::{
            AddIceCandidateError, RTCIceCandidate, RTCSessionDescription,
            RTCSessionDescriptionType, SetDescriptionError,
        },
    },
};

/// Video settings for one session.
pub type VideoSettings = StreamerVideoSettings;

/// One STUN or TURN server used during ICE.
pub type IceServer = RTCIceServer;

/// Application-supplied metadata and media configuration for one session.
///
/// The identifier is opaque to the core and is not interpreted as a node or
/// server-side session identifier.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    /// Opaque application session identifier.
    pub id: String,
    /// Requested video configuration.
    pub settings: VideoSettings,
    /// ICE servers supplied by the application.
    pub ice_servers: Vec<IceServer>,
}

/// Which part of an offer/answer exchange a description represents.
pub type SessionDescriptionType = RTCSessionDescriptionType;

/// One SDP offer, answer, provisional answer, or rollback.
pub type SessionDescription = RTCSessionDescription;

/// One ICE candidate.
pub type IceCandidate = RTCIceCandidate;

/// Signaling message emitted or accepted by a media session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Signal {
    /// Remote or local offer.
    Offer(SessionDescription),
    /// Remote or local answer.
    Answer(SessionDescription),
    /// Remote or local ICE candidate.
    IceCandidate(IceCandidate),
}

/// SDK lifecycle state independent of WebRTC-specific types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaSessionState {
    /// The peer connection has been created.
    New,
    /// ICE or DTLS negotiation is in progress.
    Connecting,
    /// Media and data can flow.
    Connected,
    /// Connectivity was temporarily lost.
    Disconnected,
    /// The connection failed and cannot recover by itself.
    Failed,
    /// The peer connection closed.
    Closed,
}

/// Failure while applying a remote description or buffered ICE candidate.
#[derive(Debug)]
pub(crate) enum NegotiationError {
    SetDescription(SetDescriptionError),
    IceCandidate(AddIceCandidateError),
}

/// Shared remote-description and ICE-candidate buffering for sender and receiver sessions.
#[derive(Default)]
pub(crate) struct NegotiationState {
    remote_description: bool,
    pending_candidates: Vec<IceCandidate>,
}

impl NegotiationState {
    pub(crate) fn remote_description_applied(&self) -> bool {
        self.remote_description
    }

    pub(crate) async fn set_remote_description(
        &mut self,
        peer: &RTCPeerConnection,
        description: SessionDescription,
    ) -> Result<(), NegotiationError> {
        peer.set_remote_description(description)
            .await
            .map_err(NegotiationError::SetDescription)?;
        self.remote_description = true;

        for candidate in std::mem::take(&mut self.pending_candidates) {
            peer.add_ice_candidate(candidate)
                .await
                .map_err(NegotiationError::IceCandidate)?;
        }

        Ok(())
    }

    pub(crate) async fn add_ice_candidate(
        &mut self,
        peer: &RTCPeerConnection,
        candidate: IceCandidate,
    ) -> Result<(), NegotiationError> {
        if self.remote_description {
            peer.add_ice_candidate(candidate)
                .await
                .map_err(NegotiationError::IceCandidate)?;
        } else {
            self.pending_candidates.push(candidate);
        }

        Ok(())
    }
}

type StateCallback = Arc<dyn Fn(MediaSessionState) + Send + Sync>;

/// Shared observer behavior for connection state and local ICE candidates.
pub(crate) struct SessionObserverBridge {
    session_id: Arc<str>,
    signaling: Arc<dyn MediaSessionSignaling>,
    on_state: Option<StateCallback>,
}

impl SessionObserverBridge {
    pub(crate) fn new(
        session_id: Arc<str>,
        signaling: Arc<dyn MediaSessionSignaling>,
        on_state: Option<StateCallback>,
    ) -> Self {
        Self {
            session_id,
            signaling,
            on_state,
        }
    }

    pub(crate) fn session_id(&self) -> &str {
        &self.session_id
    }

    pub(crate) fn on_connection_change(&self, state: PeerConnectionState) {
        let state = MediaSessionState::from(state);

        tracing::info!(
            target: "rtc",
            session_id = %self.session_id,
            state = ?state,
            "WebRTC media session state changed"
        );

        self.signaling.on_state_change(state);

        if let Some(callback) = &self.on_state {
            callback(state);
        }
    }

    pub(crate) fn on_ice_candidate(&self, candidate: IceCandidate) {
        self.signaling.on_signal(Signal::IceCandidate(candidate));
    }
}

impl From<PeerConnectionState> for MediaSessionState {
    fn from(state: PeerConnectionState) -> Self {
        match state {
            PeerConnectionState::PeerConnectionStateNew => Self::New,
            PeerConnectionState::PeerConnectionStateConnecting => Self::Connecting,
            PeerConnectionState::PeerConnectionStateConnected => Self::Connected,
            PeerConnectionState::PeerConnectionStateDisconnected => Self::Disconnected,
            PeerConnectionState::PeerConnectionStateFailed => Self::Failed,
            PeerConnectionState::PeerConnectionStateClose => Self::Closed,
        }
    }
}

/// Callbacks emitted by a sender or receiver session.
pub trait MediaSessionSignaling: Send + Sync + 'static {
    /// Receives a signaling message generated by the SDK.
    ///
    /// Deliver this message through the application's signaling transport.
    /// Callers must not block this callback.
    ///
    /// ```no_run
    /// use nictus_core::session::{MediaSessionSignaling, Signal};
    ///
    /// struct Signaling;
    ///
    /// impl MediaSessionSignaling for Signaling {
    ///     fn on_signal(&self, signal: Signal) {
    ///         println!("{signal:?}");
    ///     }
    /// }
    /// ```
    fn on_signal(&self, signal: Signal);

    /// Receives media-stream state changes.
    #[allow(unused_variables)]
    fn on_state_change(&self, state: MediaSessionState) {}

    /// Receives asynchronous media or connection failures.
    #[allow(unused_variables)]
    fn on_error(&self, message: &str) {}
}

/// Signaling implementation that ignores all callbacks.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopMediaSessionSignaling;

impl MediaSessionSignaling for NoopMediaSessionSignaling {
    fn on_signal(&self, _signal: Signal) {}
}
