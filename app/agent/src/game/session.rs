use std::time::Duration;

use futures_channel::mpsc::Sender;
use futures_util::{SinkExt, StreamExt};
use nictus_gateway::{
    GatewayFault, RTCIceCandidate, RTCSessionDescription, RTCSessionDescriptionType, Signal,
    SignalInput, SignalOutput, VideoCodec,
};
use serde_json::{Value, json};
use tokio::{
    runtime::Handle,
    sync::{OwnedSemaphorePermit, mpsc::Receiver},
};

use super::{bridge::BridgeClient, process::GameProcess};

/// One Gateway session mapped onto one game-owned Core session.
pub struct GameSession {
    bridge: BridgeClient,
    audio_enabled: bool,
}

impl GameSession {
    pub fn new(bridge: BridgeClient, audio_enabled: bool) -> Self {
        Self {
            bridge,
            audio_enabled,
        }
    }

    /// Opens the bridge session and ties the game process to the returned stream.
    pub async fn open(
        self,
        session: nictus_gateway::Session,
        input: SignalInput,
        process: GameProcess,
        permit: OwnedSemaphorePermit,
    ) -> anyhow::Result<SignalOutput> {
        let session_id = session.id.clone();
        let notifications = self.bridge.register_session(&session_id);
        let mut open_cleanup = SessionOpenCleanup {
            bridge: self.bridge.clone(),
            session_id: session_id.clone(),
            opened: false,
        };

        if let Err(error) = self
            .bridge
            .request(
                "session.open",
                build_open_params(&session, self.audio_enabled),
            )
            .await
        {
            return Err(anyhow::anyhow!("failed to open game session: {error:#}"));
        }

        open_cleanup.opened = true;
        tracing::info!(session_id, "game media session opened");

        let (output, receiver) = futures_channel::mpsc::channel(64);
        tokio::spawn({
            let bridge = self.bridge;
            let session_id = session_id.clone();

            async move {
                let _permit = permit;
                let _process = process;
                let _registration = SessionRegistration {
                    bridge: bridge.clone(),
                    session_id: session_id.clone(),
                };

                run_session(bridge, session_id, input, notifications, output).await;
            }
        });

        Ok(Box::pin(receiver) as SignalOutput)
    }
}

struct SessionOpenCleanup {
    bridge: BridgeClient,
    session_id: String,
    opened: bool,
}

impl Drop for SessionOpenCleanup {
    fn drop(&mut self) {
        if self.opened {
            return;
        }

        self.bridge.unregister_session(&self.session_id);
        let Ok(runtime) = Handle::try_current() else {
            return;
        };

        let bridge = self.bridge.clone();
        let session_id = self.session_id.clone();
        runtime.spawn(async move {
            close_game_session(bridge, session_id).await;
        });
    }
}

struct SessionRegistration {
    bridge: BridgeClient,
    session_id: String,
}

impl Drop for SessionRegistration {
    fn drop(&mut self) {
        self.bridge.unregister_session(&self.session_id);
    }
}

async fn run_session(
    bridge: BridgeClient,
    session_id: String,
    mut input: SignalInput,
    mut notifications: Receiver<Value>,
    mut output: Sender<Result<Signal, GatewayFault>>,
) {
    loop {
        tokio::select! {
            signal = input.next() => {
                let Some(signal) = signal else {
                    break;
                };

                let params = build_plugin_signal(&session_id, &signal);
                if let Err(error) = bridge.request("session.signal", params).await {
                    tracing::warn!(
                        session_id,
                        %error,
                        "failed to deliver a console signal to the game"
                    );
                    let _ = output
                        .send(Err(GatewayFault::new(format!(
                            "failed to apply a remote signal: {error:#}"
                        ))))
                        .await;
                    break;
                }
            }
            notification = notifications.recv() => {
                let Some(notification) = notification else {
                    break;
                };

                match handle_notification(&session_id, notification) {
                    NotificationAction::Continue => {}
                    NotificationAction::Forward(result) => {
                        let failed = result.is_err();
                        if output.send(result).await.is_err() || failed {
                            break;
                        }
                    }
                    NotificationAction::Close => break,
                }
            }
        }
    }

    close_game_session(bridge, session_id).await;
}

async fn close_game_session(bridge: BridgeClient, session_id: String) {
    let _ = tokio::time::timeout(
        Duration::from_secs(2),
        bridge.request("session.close", json!({ "sessionId": session_id })),
    )
    .await;
}

enum NotificationAction {
    Continue,
    Forward(Result<Signal, GatewayFault>),
    Close,
}

fn handle_notification(session_id: &str, notification: Value) -> NotificationAction {
    let method = notification
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let params = notification.get("params").unwrap_or(&Value::Null);

    match method {
        "session.ready" => {
            tracing::info!(session_id, "game Core session is ready");
            NotificationAction::Continue
        }
        "session.signal" => match parse_plugin_signal(params) {
            Ok(signal) => NotificationAction::Forward(Ok(signal)),
            Err(error) => {
                tracing::warn!(session_id, %error, "invalid signal from the game");
                NotificationAction::Forward(Err(GatewayFault::new(error)))
            }
        },
        "session.state" => {
            let state = params
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("unknown");

            match state {
                "connected" => {
                    tracing::info!(session_id, "game media session connected");
                    NotificationAction::Continue
                }
                "failed" => {
                    tracing::warn!(session_id, "game media session failed");
                    NotificationAction::Forward(Err(GatewayFault::new(
                        "the game media session failed",
                    )))
                }
                "closed" => NotificationAction::Close,
                _ => {
                    tracing::debug!(session_id, state, "game media session state changed");
                    NotificationAction::Continue
                }
            }
        }
        "session.error" => {
            let status = params.get("status").and_then(Value::as_i64).unwrap_or(-1);
            let message = params
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("the game session reported an error");

            tracing::warn!(session_id, status, message, "game session error");
            NotificationAction::Forward(Err(GatewayFault::new(format!(
                "game Core error {status}: {message}"
            ))))
        }
        "session.closed" => NotificationAction::Close,
        _ => {
            tracing::debug!(
                session_id,
                method,
                "ignoring unknown game bridge notification"
            );
            NotificationAction::Continue
        }
    }
}

fn build_open_params(session: &nictus_gateway::Session, audio_enabled: bool) -> Value {
    let ice_servers = session
        .ice_servers
        .iter()
        .map(|server| {
            let mut value = serde_json::Map::new();
            value.insert("urls".to_owned(), json!(server.urls));
            if let Some(username) = &server.username {
                value.insert("username".to_owned(), json!(username));
            }
            if let Some(credential) = &server.credential {
                value.insert("credential".to_owned(), json!(credential));
            }

            Value::Object(value)
        })
        .collect::<Vec<_>>();

    json!({
        "sessionId": session.id,
        "session": {
            "id": session.id,
            "video": {
                "codec": codec_name(session.settings.codec),
                "width": session.settings.resolution.width,
                "height": session.settings.resolution.height,
                "fps": session.settings.fps,
                "bitrateKbps": session.settings.bitrate_kbps
            },
            "iceServers": ice_servers
        },
        "audioEnabled": audio_enabled
    })
}

fn build_plugin_signal(session_id: &str, signal: &Signal) -> Value {
    let signal = match signal {
        Signal::Offer(description) => description_json("offer", description),
        Signal::Answer(description) => description_json("answer", description),
        Signal::IceCandidate(candidate) => json!({
            "kind": "iceCandidate",
            "candidate": candidate.candidate,
            "sdpMid": candidate.sdp_mid,
            "sdpMlineIndex": candidate.sdp_mline_index
        }),
    };

    json!({
        "sessionId": session_id,
        "signal": signal
    })
}

fn description_json(kind: &str, description: &RTCSessionDescription) -> Value {
    json!({
        "kind": kind,
        "descriptionType": description_type_name(description.kind),
        "sdp": description.sdp
    })
}

fn parse_plugin_signal(params: &Value) -> Result<Signal, String> {
    let signal = params
        .get("signal")
        .ok_or_else(|| "session.signal is missing params.signal".to_owned())?;
    let kind = signal
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| "session.signal is missing signal.kind".to_owned())?;

    match kind {
        "offer" | "answer" => {
            let description_type = signal
                .get("descriptionType")
                .and_then(Value::as_str)
                .ok_or_else(|| "SDP signal is missing descriptionType".to_owned())?;
            let kind = parse_description_type(description_type)?;
            let sdp = signal
                .get("sdp")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| "SDP signal is missing sdp".to_owned())?
                .to_owned();
            let description = RTCSessionDescription { kind, sdp };

            Ok(match signal.get("kind").and_then(Value::as_str) {
                Some("offer") => Signal::Offer(description),
                Some("answer") => Signal::Answer(description),
                _ => unreachable!("kind was matched above"),
            })
        }
        "iceCandidate" => {
            let candidate = signal
                .get("candidate")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| "ICE candidate is missing candidate".to_owned())?
                .to_owned();
            let sdp_mid = signal
                .get("sdpMid")
                .and_then(Value::as_str)
                .ok_or_else(|| "ICE candidate is missing sdpMid".to_owned())?
                .to_owned();
            let sdp_mline_index = signal
                .get("sdpMlineIndex")
                .and_then(Value::as_u64)
                .and_then(|value| u8::try_from(value).ok())
                .ok_or_else(|| "ICE candidate sdpMlineIndex must fit in one byte".to_owned())?;

            Ok(Signal::IceCandidate(RTCIceCandidate {
                candidate,
                sdp_mid,
                sdp_mline_index,
            }))
        }
        other => Err(format!("unsupported bridge signal kind '{other}'")),
    }
}

fn parse_description_type(value: &str) -> Result<RTCSessionDescriptionType, String> {
    Ok(match value {
        "offer" => RTCSessionDescriptionType::Offer,
        "prAnswer" | "pranswer" => RTCSessionDescriptionType::PrAnswer,
        "answer" => RTCSessionDescriptionType::Answer,
        "rollback" => RTCSessionDescriptionType::Rollback,
        other => return Err(format!("unsupported SDP description type '{other}'")),
    })
}

fn description_type_name(value: RTCSessionDescriptionType) -> &'static str {
    match value {
        RTCSessionDescriptionType::Offer => "offer",
        RTCSessionDescriptionType::PrAnswer => "prAnswer",
        RTCSessionDescriptionType::Answer => "answer",
        RTCSessionDescriptionType::Rollback => "rollback",
    }
}

fn codec_name(codec: VideoCodec) -> &'static str {
    match codec {
        VideoCodec::AVC => "avc",
        VideoCodec::HEVC => "hevc",
        VideoCodec::AV1 => "av1",
    }
}
