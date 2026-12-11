//! Windows cursor visibility monitoring.

use std::{
    mem::size_of,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{RecvTimeoutError, Sender, channel},
    },
    thread::Builder,
    time::Duration,
};

use windows::Win32::UI::WindowsAndMessaging::{CURSOR_SHOWING, CURSORINFO, GetCursorInfo};

use crate::input::{HostCursorState, Result};

const CURSOR_POLL_INTERVAL: Duration = Duration::from_millis(100);
const CURSOR_HEARTBEAT_TICKS: u32 = 10;

/// Reads the current Windows pointer visibility.
pub(crate) struct CursorStateProbe;

impl CursorStateProbe {
    /// Creates one cursor-state probe.
    pub(crate) const fn new() -> Self {
        Self
    }

    /// Reads the current pointer visibility.
    pub(crate) fn read(&self) -> Result<HostCursorState> {
        let mut info = CURSORINFO {
            cbSize: size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };

        unsafe {
            GetCursorInfo(&mut info)?;
        }

        Ok(HostCursorState::new(info.flags.0 & CURSOR_SHOWING.0 != 0))
    }
}

impl Default for CursorStateProbe {
    fn default() -> Self {
        Self::new()
    }
}

/// Owns periodic host cursor detection and visibility publication.
pub(crate) struct CursorStateMonitor {
    stop: Option<Sender<()>>,
    visible: Arc<AtomicBool>,
}

impl CursorStateMonitor {
    /// Starts one cursor monitor.
    ///
    /// `publish` returns whether the current state reached the browser. Failed
    /// publication is retried on later polling ticks.
    pub(crate) fn start<F>(publish: F) -> Result<Self>
    where
        F: Fn(HostCursorState) -> bool + Send + Sync + 'static,
    {
        let visible = Arc::new(AtomicBool::new(true));
        let worker_visible = visible.clone();
        let publish = Arc::new(publish);
        let (stop, stop_rx) = channel();

        Builder::new()
            .name("nictus-cursor".to_owned())
            .spawn(move || {
                let probe = CursorStateProbe::new();
                let mut last_sent_visibility = None;
                let mut heartbeat_ticks = 0;
                let mut failure_logged = false;

                loop {
                    match stop_rx.recv_timeout(CURSOR_POLL_INTERVAL) {
                        Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
                        Err(RecvTimeoutError::Timeout) => {}
                    }

                    let state = match probe.read() {
                        Ok(state) => {
                            failure_logged = false;
                            state
                        }
                        Err(error) => {
                            if !failure_logged {
                                tracing::warn!(%error, "failed to read host cursor state");
                                failure_logged = true;
                            }

                            HostCursorState::new(true)
                        }
                    };

                    let current = state.is_visible();
                    worker_visible.store(current, Ordering::Release);
                    heartbeat_ticks += 1;
                    if (last_sent_visibility != Some(current)
                        || heartbeat_ticks >= CURSOR_HEARTBEAT_TICKS)
                        && publish(state)
                    {
                        last_sent_visibility = Some(current);
                        heartbeat_ticks = 0;
                    }
                }
            })
            .map_err(crate::input::InputError::Io)?;

        Ok(Self {
            stop: Some(stop),
            visible,
        })
    }

    /// Returns shared visibility updated after every polling tick.
    pub(crate) fn shared_visibility(&self) -> Arc<AtomicBool> {
        self.visible.clone()
    }

    fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

impl Drop for CursorStateMonitor {
    fn drop(&mut self) {
        self.stop();
    }
}
