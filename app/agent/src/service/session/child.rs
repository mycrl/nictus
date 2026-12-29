//! Game-process bridge launcher and signaling relay.
//!
//! Games that support the bridge connect to one Agent-owned named-pipe listener
//! after being launched. The launcher correlates the accepted pipe with the
//! game's PID, performs the bridge startup handshake, and keeps the child
//! process alive exactly as long as its [`Child`] session owns it.

use std::{collections::HashMap, process::Stdio, sync::Arc, time::Duration};

use anyhow::{Result, anyhow};
use nictus_agent_bridge::{BridgeServer, Channel, ChildBridgeService, Message};
use nictus_core::session::{MediaSessionConfig, MediaSessionSignaling, MediaSessionState};
use tokio::{process::Command, sync::Mutex};

use super::Signaling;
use crate::configure::Game;
use crate::service::compatible::Convert;

/// Launches bridge-aware games and owns accepted pipe connections until a
/// matching session claims them.
pub struct ChildLauncher {
    /// Accepted bridge handles keyed by the client process ID. A background
    /// task inserts each connection; `create_child` removes it after matching
    /// the PID of the process it launched.
    childs: Arc<Mutex<HashMap<u32, ChildBridgeService>>>,
}

impl ChildLauncher {
    /// Creates the Agent-wide named-pipe listener and starts accepting clients.
    ///
    /// The pipe name is fixed, so a second launcher in the same Agent process
    /// fails during `BridgeServer::new`. Accepted connections are retained
    /// until a game session claims them.
    pub fn new() -> Result<Self> {
        let childs: Arc<Mutex<HashMap<u32, ChildBridgeService>>> = Default::default();

        {
            let childs = childs.clone();
            let mut server = BridgeServer::new()?;

            tokio::spawn(async move {
                // The service may launch several games over its lifetime. Each
                // accept consumes one ChildBridgeService and installs the next
                // pipe instance before waiting for another child.
                loop {
                    match server.accept().await {
                        Ok(child) => {
                            let pid = child.pid();

                            childs.lock().await.insert(pid, child);
                        }
                        Err(error) => {
                            tracing::warn!(%error, "failed to accept game bridge connection");
                            tokio::time::sleep(Duration::from_millis(500)).await;
                        }
                    }
                }
            });
        }

        Ok(Self { childs })
    }

    /// Launches `source` and starts its bridged media session.
    ///
    /// The method polls the accepted-pipe map for the launched PID once every
    /// 500 ms for up to 30 seconds, then performs the named-pipe startup
    /// handshake with the supplied [`MediaSessionConfig`]. The returned
    /// [`Child`] keeps the operating-system process handle and relay task.
    pub async fn create_child(
        &self,
        config: MediaSessionConfig,
        source: &Game,
        signaling: Signaling,
    ) -> Result<Child> {
        tracing::info!(
            game = %source.name,
            executable = %source.executable.display(),
            "launching game source"
        );

        let mut process = Command::new(&source.executable)
            .args(&source.arguments)
            .current_dir(
                source
                    .executable
                    .as_path()
                    .parent()
                    .ok_or_else(|| anyhow!("executable not a file path"))?,
            )
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;

        let pid = process
            .id()
            .ok_or_else(|| anyhow!("not found child process id"))?;

        if let Some(mut stdout) = process.stdout.take() {
            tokio::spawn(async move {
                let _ = tokio::io::copy(&mut stdout, &mut tokio::io::stdout()).await;
            });
        }

        if let Some(mut stderr) = process.stderr.take() {
            tokio::spawn(async move {
                let _ = tokio::io::copy(&mut stderr, &mut tokio::io::stderr()).await;
            });
        }

        tracing::info!(%pid, game = %source.name, "game process started");

        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let connection = loop {
            // A bridge-aware game may take time to initialize and connect. Its
            // pipe server is shared by all games, so the PID is the only
            // association between this launch and an accepted connection.
            if let Some(status) = process.try_wait()? {
                self.childs.lock().await.remove(&pid);

                return Err(anyhow!(
                    "game exited before connecting to the Agent bridge: {status}"
                ));
            }

            if let Some(connection) = self.childs.lock().await.remove(&pid) {
                break connection;
            }

            if tokio::time::Instant::now() >= deadline {
                return Err(anyhow!("not found child pipe connection"));
            }

            tokio::time::sleep(Duration::from_millis(500)).await;
        };

        tracing::info!(%pid, "game bridge connected");

        let channel = tokio::time::timeout(
            Duration::from_secs(30),
            connection.start_to_channel(config.convert()),
        )
        .await
        .map_err(|_| anyhow!("timed out starting the game bridge session"))?
        .map_err(|error| anyhow!("game bridge handshake failed for pid {pid}: {error}"))?;

        tracing::info!(%pid, "game media session started");

        Ok(Child::new(process, channel, signaling))
    }
}

/// One launched game process whose media session communicates over the bridge.
///
/// The relay task owns the process handle, so aborting the task when this value
/// is dropped terminates the game. The task also finishes when the process
/// exits or the bridge pipe closes, which ends the Gateway output stream.
pub struct Child {
    relay: tokio::task::JoinHandle<()>,
}

impl Child {
    /// Starts the bidirectional gateway-to-bridge relay and process monitor.
    ///
    /// The task owns the child process. A bridge failure, a closed Gateway
    /// input, or process exit ends the task and drops [`Signaling`], closing the
    /// output stream returned to the Broker.
    fn new(mut process: tokio::process::Child, channel: Channel, signaling: Signaling) -> Self {
        let relay = tokio::spawn(async move {
            loop {
                tokio::select! {
                    message = channel.recv() => {
                        match message {
                            Ok(message) => match message {
                                Message::Signal(signal) => {
                                    signaling.on_signal(signal.convert());
                                }
                                Message::Error(error) => {
                                    signaling.on_error(&error);
                                }
                                Message::StateChange(state) => {
                                    let state: MediaSessionState = state.convert();

                                    signaling.on_state_change(state);

                                    if matches!(
                                        state,
                                        MediaSessionState::Failed | MediaSessionState::Closed
                                    ) {
                                        break;
                                    }
                                }
                            },
                            Err(error) => {
                                signaling.on_error(&format!("game bridge closed: {error}"));

                                break;
                            }
                        }
                    }
                    signal = signaling.recv_signal() => {
                        match signal {
                            Some(signal) => {
                                if let Err(error) = channel.send(Message::Signal(signal.convert())) {
                                    signaling.on_error(&format!(
                                        "failed to send signal to game bridge: {error}"
                                    ));

                                    break;
                                }
                            }
                            None => break,
                        }
                    }
                    status = process.wait() => {
                        match status {
                            Ok(status) => {
                                signaling.on_error(&format!("game process exited: {status}"));
                            }
                            Err(error) => {
                                signaling.on_error(&format!(
                                    "failed to wait for game process: {error}"
                                ));
                            }
                        }

                        break;
                    }
                }
            }
        });

        Self { relay }
    }
}

impl Drop for Child {
    /// Aborts the relay; dropping its captured `kill_on_drop` process handle
    /// requests termination of the game.
    fn drop(&mut self) {
        self.relay.abort();
    }
}
