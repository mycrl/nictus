//! Sender-side keyboard and mouse injection through USB/IP.

mod cursor;
mod service;

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{RecvTimeoutError, SyncSender, TrySendError, sync_channel},
    },
    thread::Builder,
    time::Duration,
};

pub(crate) use cursor::CursorStateMonitor;

use crate::input::{HostCursorState, InputMessage};

const INPUT_QUEUE: usize = 256;
const INPUT_WORKER_STOP_INTERVAL: Duration = Duration::from_millis(100);

/// Cloneable dispatcher for one bounded input worker queue.
#[derive(Clone)]
pub(crate) struct InputDispatcher {
    sender: SyncSender<InputMessage>,
    stopped: Arc<AtomicBool>,
}

impl InputDispatcher {
    /// Queues one input event without blocking the WebRTC callback.
    pub(crate) fn send(&self, message: InputMessage) {
        match self.sender.try_send(message) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                tracing::warn!(
                    target: "input",
                    "dropping remote input because the queue is full"
                );
            }
            Err(TrySendError::Disconnected(_)) => {
                self.stopped.store(true, Ordering::Release);
            }
        }
    }
}

/// Owns keyboard/mouse injection and host cursor visibility monitoring.
pub(crate) struct InputWorker {
    dispatcher: InputDispatcher,
    _cursor: CursorStateMonitor,
}

impl InputWorker {
    /// Starts HID injection and host cursor visibility monitoring.
    pub(crate) fn start<F>(publish_cursor: F) -> Result<Self>
    where
        F: Fn(HostCursorState) -> bool + Send + Sync + 'static,
    {
        let cursor = CursorStateMonitor::start(publish_cursor)?;
        let stopped = Arc::new(AtomicBool::new(false));
        let worker_stopped = stopped.clone();
        let (sender, receiver) = sync_channel::<InputMessage>(INPUT_QUEUE);
        let mut input = Input::new()?;

        Builder::new()
            .name("nictus-input".to_owned())
            .spawn(move || {
                while !worker_stopped.load(Ordering::Acquire) {
                    let message = match receiver.recv_timeout(INPUT_WORKER_STOP_INTERVAL) {
                        Ok(message) => message,
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => break,
                    };

                    if let Err(error) = input.send(&message) {
                        tracing::warn!(%error, "failed to inject browser input");
                    }
                }
            })
            .map_err(InputError::Io)?;

        Ok(Self {
            dispatcher: InputDispatcher { sender, stopped },
            _cursor: cursor,
        })
    }

    /// Returns a cloneable handle for queuing browser input.
    pub(crate) fn dispatcher(&self) -> InputDispatcher {
        self.dispatcher.clone()
    }

    /// Stops accepting and injecting browser input.
    pub(crate) fn stop(&mut self) {
        self.dispatcher.stopped.store(true, Ordering::Release);
    }
}

/// The USB/IP-backed input injector.
#[derive(Debug)]
pub struct Input {
    usbip: service::UsbIp,
}

impl Input {
    /// Starts the loopback USB/IP server and attaches its HID device.
    ///
    /// ```no_run
    /// use nictus_core::sender::input::Input;
    ///
    /// fn start() -> Result<Input, nictus_core::sender::input::InputError> {
    ///     Input::new()
    /// }
    /// ```
    pub fn new() -> Result<Self> {
        Ok(Self {
            usbip: service::UsbIp::start()?,
        })
    }

    /// Injects one message already deserialized by serde at the RTC boundary.
    pub fn send(&mut self, message: &InputMessage) -> Result<()> {
        self.usbip.send(message)
    }
}

/// Result type used by sender-side input injection.
pub type Result<T> = std::result::Result<T, InputError>;

/// An input event could not be inserted into the Windows input stream.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum InputError {
    /// The renderer sent malformed or incompatible MessagePack.
    #[error("invalid input message: {0}")]
    InvalidMessage(#[from] rmp_serde::decode::Error),

    /// A Windows cursor API failed while reading pointer state.
    #[error("Windows cursor operation failed: {0}")]
    Windows(#[from] windows::core::Error),

    /// A USB/IP operation failed.
    #[error("USB/IP input failed: {0}")]
    UsbIp(String),

    /// usbip-win2 or its command-line client could not be found.
    #[error("usbip-win2 is unavailable; install it or set USBIP_EXE")]
    UsbIpUnavailable,

    /// A USB/IP backend I/O operation failed.
    #[error("USB/IP input I/O failed: {0}")]
    Io(#[from] std::io::Error),

    /// The input event cannot be represented by the HID device.
    #[error("the USB HID input device does not support this event")]
    UnsupportedEvent,
}
