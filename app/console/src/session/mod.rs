mod signaling;

use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result, anyhow};
use nictus_core::{Nictus, receiver::ReceiverSessionConfig, session::MediaSessionState};
use nictus_gateway::console::ConsoleSession;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use winit::{event::WindowEvent, window::Window};

use crate::{command::SessionCommand, model::Model};

use self::signaling::{ConsoleSignaling, core_session_info, core_signal};

/// Notification sent back to the controller after one session worker exits.
pub struct SessionEnded {
    /// Session token assigned by the controller.
    pub token: u64,
    /// Failure description when the worker exited unexpectedly.
    pub error: Option<String>,
}

/// Inputs required to start one session worker thread.
pub struct SessionContext {
    /// Session token assigned by the controller.
    pub token: u64,
    /// Shared SDK instance.
    pub nictus: Arc<Nictus>,
    /// Open gateway signaling session.
    pub console: ConsoleSession,
    /// Native video window owned by the renderer.
    pub window: Arc<Window>,
    /// Commands from the controller and native window event loop.
    pub commands: UnboundedReceiver<SessionCommand>,
    /// Shared console model.
    pub model: Arc<Model>,
    /// Completion notification channel.
    pub events: UnboundedSender<SessionEnded>,
}

/// Runs one session worker until the window closes, the user disconnects, or
/// the media session fails.
pub async fn run(context: SessionContext) -> Result<()> {
    let SessionContext {
        token,
        nictus,
        mut console,
        window,
        mut commands,
        model,
        events,
    } = context;

    let result = run_session(&nictus, &mut console, &window, &mut commands, &model).await;
    let _ = events.send(SessionEnded {
        token,
        error: result.as_ref().err().map(|error| format!("{error:#}")),
    });

    result.map(|_| ())
}

async fn run_session(
    nictus: &Nictus,
    console: &mut ConsoleSession,
    window: &Arc<Window>,
    commands: &mut UnboundedReceiver<SessionCommand>,
    model: &Arc<Model>,
) -> Result<String> {
    let session_info = core_session_info(console.session());
    let signaling = ConsoleSignaling::new(console.signal_sender(), Arc::clone(model));
    let mut config = ReceiverSessionConfig::new();
    config.audio_enabled = true;
    config.allow_software_decode = true;

    let mut receiver = nictus
        .create_receiver(config, session_info, signaling, Arc::clone(window))
        .await
        .context("failed to create receiver")?;

    let audio_state = receiver.set_audio_enabled(model.audio_enabled());
    model.set_audio_state(audio_state);
    receiver.set_control_enabled(model.control_enabled());
    let enhancement_state = receiver.set_video_enhancement(model.enhancement_config());
    model.set_enhancement_state(enhancement_state);

    receiver.start().await.context("failed to start receiver")?;

    let mut stats_interval = tokio::time::interval(Duration::from_secs(1));
    stats_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut state_interval = tokio::time::interval(Duration::from_millis(100));
    state_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let reason = 'session: loop {
        tokio::select! {
            signal = console.next_signal() => {
                match signal {
                    Some(Ok(signal)) => {
                        if let Err(error) = receiver.on_signal(core_signal(signal)).await {
                            break 'session format!("failed to apply remote signal: {error}");
                        }
                    }
                    Some(Err(error)) => break 'session format!("signaling failed: {error}"),
                    None => break 'session "signaling stream closed".to_owned(),
                }
            }
            command = commands.recv() => {
                let Some(command) = command else {
                    break 'session "controller channel closed".to_owned();
                };

                match command {
                    SessionCommand::WindowEvent(event) => {
                        receiver.handle_window_event(&event);

                        if matches!(event, WindowEvent::CloseRequested) {
                            break 'session "window closed".to_owned();
                        }
                    }
                    SessionCommand::DeviceEvent(event) => {
                        receiver.handle_device_event(&event);
                    }
                    SessionCommand::SetAudioEnabled(enabled) => {
                        let state = receiver.set_audio_enabled(enabled);
                        model.set_audio_state(state);
                        model.set_audio_enabled(enabled);
                    }
                    SessionCommand::SetControlEnabled(enabled) => {
                        model.set_control_enabled(enabled);
                        receiver.set_control_enabled(enabled);
                    }
                    SessionCommand::SetEnhancement(config) => {
                        model.set_enhancement_config(config);
                        let state = receiver.set_video_enhancement(config);
                        model.set_enhancement_state(state);
                    }
                    SessionCommand::Close => break 'session "disconnected".to_owned(),
                }
            }
            _ = stats_interval.tick() => {
                match receiver.stats().await {
                    Ok(stats) => model.set_session_stats(stats),
                    Err(error) => tracing::warn!(%error, "failed to read receiver statistics"),
                }
            }
            _ = state_interval.tick() => {
                let state = receiver.state();
                model.set_session_state(state);
                model.set_host_cursor_visible(receiver.host_cursor_visible());
                model.set_audio_state(receiver.audio_playback_state());

                if state == MediaSessionState::Failed {
                    break 'session "WebRTC connection failed".to_owned();
                }

                if state == MediaSessionState::Closed {
                    break 'session "connection closed".to_owned();
                }
            }
        }
    };

    receiver.shutdown();
    model.set_session_state(MediaSessionState::Closed);

    if reason == "disconnected" || reason == "window closed" {
        return Ok(reason);
    }

    if reason.starts_with("WebRTC connection")
        || reason.starts_with("signaling")
        || reason.starts_with("failed")
    {
        return Err(anyhow!(reason));
    }

    Ok(reason)
}
