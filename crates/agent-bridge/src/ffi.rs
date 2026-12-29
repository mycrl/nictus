//! C ABI for the game-process side of the Agent bridge.
//!
//! The ABI deliberately exposes polling rather than callbacks. An Unreal
//! module can drain events from its game-thread ticker, while pipe I/O and
//! JSON framing remain owned by this crate on a dedicated worker thread.

use std::{
    ffi::{CStr, c_char},
    io, ptr,
    sync::{
        Arc,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use crate::{Channel, InnerMessage, MediaSessionState, Message, PIPE_NAME, Signal, Socket};

use parking_lot::Mutex;
use tokio::{
    net::windows::named_pipe::ClientOptions,
    sync::{mpsc as tokio_mpsc, oneshot},
};

/// Binary ABI implemented by this header and library.
pub const ABI_VERSION: u32 = 1;

/// Result of an FFI operation.
#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NictusAgentBridgeStatus {
    /// Operation completed.
    Ok = 0,
    /// No event was available before the poll timeout.
    Timeout = 1,
    /// The bridge has closed.
    Closed = 2,
    /// An argument or JSON payload was invalid.
    InvalidArgument = 3,
    /// The operation is invalid in the current lifecycle state.
    InvalidState = 4,
    /// The worker or operating system failed.
    InternalError = 5,
}

/// Event delivered to the host game process.
#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NictusAgentBridgeEventKind {
    /// The Agent requested one session. The payload is
    /// [`MediaSessionConfig`](crate::MediaSessionConfig) JSON.
    Start = 0,
    /// The Agent sent WebRTC signaling. The payload is
    /// [`Signal`](crate::Signal) JSON.
    Signal = 1,
    /// The Agent reported session state. The payload is the lowercase state
    /// name.
    State = 2,
    /// The Agent reported an error. The payload is UTF-8 text.
    Error = 3,
    /// The pipe closed. The payload is an optional UTF-8 diagnostic.
    Closed = 4,
}

/// One owned event returned by [`nictus_agent_bridge_client_poll`].
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NictusAgentBridgeEvent {
    /// Event discriminator.
    pub kind: NictusAgentBridgeEventKind,
    /// UTF-8 payload bytes, or null when `payload_size` is zero.
    pub payload: *mut c_char,
    /// Number of bytes in `payload`.
    pub payload_size: usize,
}

impl Default for NictusAgentBridgeEvent {
    fn default() -> Self {
        Self {
            kind: NictusAgentBridgeEventKind::Closed,
            payload: ptr::null_mut(),
            payload_size: 0,
        }
    }
}

struct SharedState {
    pending_start: Mutex<Option<oneshot::Sender<Result<(), String>>>>,
    outgoing: tokio_mpsc::UnboundedSender<Message>,
    stop: tokio_mpsc::UnboundedSender<()>,
}

struct QueuedEvent {
    kind: NictusAgentBridgeEventKind,
    payload: String,
}

/// Opaque bridge client owned by the host game.
pub struct NictusAgentBridgeClient {
    shared: Arc<SharedState>,
    events: Receiver<QueuedEvent>,
    worker: Option<JoinHandle<()>>,
}

impl Drop for NictusAgentBridgeClient {
    fn drop(&mut self) {
        let _ = self.shared.stop.send(());

        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn send_event(sender: &Sender<QueuedEvent>, kind: NictusAgentBridgeEventKind, payload: String) {
    if !payload.is_empty()
        && matches!(
            kind,
            NictusAgentBridgeEventKind::Error | NictusAgentBridgeEventKind::Closed
        )
    {
        eprintln!("[NictusAgentBridge] {kind:?}: {payload}");
    }

    let _ = sender.send(QueuedEvent { kind, payload });
}

fn run_worker(
    shared: Arc<SharedState>,
    events: Sender<QueuedEvent>,
    mut stop: tokio_mpsc::UnboundedReceiver<()>,
    mut outgoing: tokio_mpsc::UnboundedReceiver<Message>,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            send_event(
                &events,
                NictusAgentBridgeEventKind::Error,
                format!("failed to create agent bridge runtime: {error}"),
            );

            send_event(&events, NictusAgentBridgeEventKind::Closed, String::new());

            return;
        }
    };

    let result: io::Result<()> = runtime.block_on(async {
        let socket = Arc::new(Socket::from(ClientOptions::new().open(PIPE_NAME)?));

        let message = tokio::select! {
            _ = stop.recv() => return Ok(()),
            message = socket.recv() => message?,
        };

        let InnerMessage::Start(config) = message else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected a session start message",
            ));
        };

        let payload = serde_json::to_string(&config).map_err(io::Error::other)?;
        let (accepted, result) = oneshot::channel();

        *shared.pending_start.lock() = Some(accepted);

        send_event(&events, NictusAgentBridgeEventKind::Start, payload);

        let result = tokio::select! {
            _ = stop.recv() => return Ok(()),
            result = result => result.unwrap_or_else(|_| Err("bridge host stopped".to_owned())),
        };

        socket.send(InnerMessage::StartResult(result.clone()))?;

        if let Err(error) = result {
            send_event(&events, NictusAgentBridgeEventKind::Closed, error);
            let _ = stop.recv().await;

            return Ok(());
        }

        eprintln!("[NictusAgentBridge] startup accepted");

        let channel = Channel(socket);

        loop {
            tokio::select! {
                _ = stop.recv() => break,
                outgoing_message = outgoing.recv() => {
                    let Some(message) = outgoing_message else {
                        break;
                    };

                    match &message {
                        Message::Signal(signal) => eprintln!(
                            "[NictusAgentBridge] core -> agent signal {}",
                            match signal {
                                Signal::Offer(_) => "offer",
                                Signal::Answer(_) => "answer",
                                Signal::IceCandidate(_) => "ice-candidate",
                            }
                        ),
                        Message::StateChange(state) => {
                            eprintln!("[NictusAgentBridge] core -> agent state {state:?}")
                        }
                        Message::Error(_) => eprintln!("[NictusAgentBridge] core -> agent error"),
                    }

                    if let Err(error) = channel.send(message) {
                        send_event(&events, NictusAgentBridgeEventKind::Closed, error.to_string());

                        break;
                    }
                },
                incoming_message = channel.recv() => match incoming_message {
                    Ok(Message::Signal(signal)) => {
                        eprintln!(
                            "[NictusAgentBridge] agent -> core signal {}",
                            match &signal {
                                Signal::Offer(_) => "offer",
                                Signal::Answer(_) => "answer",
                                Signal::IceCandidate(_) => "ice-candidate",
                            }
                        );

                        let Ok(payload) = serde_json::to_string(&signal) else {
                            send_event(
                                &events,
                                NictusAgentBridgeEventKind::Error,
                                "failed to encode an Agent signal".to_owned(),
                            );

                            continue;
                        };

                        send_event(&events, NictusAgentBridgeEventKind::Signal, payload);
                    }
                    Ok(Message::StateChange(state)) => {
                        let payload = match state {
                            MediaSessionState::New => "new",
                            MediaSessionState::Connecting => "connecting",
                            MediaSessionState::Connected => "connected",
                            MediaSessionState::Disconnected => "disconnected",
                            MediaSessionState::Failed => "failed",
                            MediaSessionState::Closed => "closed",
                        };

                        send_event(
                            &events,
                            NictusAgentBridgeEventKind::State,
                            payload.to_owned(),
                        );
                    }
                    Ok(Message::Error(error)) => {
                        send_event(&events, NictusAgentBridgeEventKind::Error, error);
                    }
                    Err(error) => {
                        send_event(
                            &events,
                            NictusAgentBridgeEventKind::Closed,
                            error.to_string(),
                        );

                        break;
                    }
                },
            }
        }

        Ok(())
    });

    if let Err(error) = result {
        send_event(
            &events,
            NictusAgentBridgeEventKind::Error,
            error.to_string(),
        );

        send_event(&events, NictusAgentBridgeEventKind::Closed, String::new());
    }
}

/// Returns the bridge ABI version implemented by the loaded library.
#[unsafe(no_mangle)]
pub extern "C" fn nictus_agent_bridge_get_abi_version() -> u32 {
    ABI_VERSION
}

/// Creates one child-side bridge client and starts its worker thread.
///
/// # Safety
///
/// `out_client` must be a valid writable pointer. The returned handle must be
/// released with [`nictus_agent_bridge_client_destroy`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_agent_bridge_client_create(
    out_client: *mut *mut NictusAgentBridgeClient,
) -> NictusAgentBridgeStatus {
    if out_client.is_null() {
        return NictusAgentBridgeStatus::InvalidArgument;
    }

    unsafe {
        *out_client = ptr::null_mut();
    }

    let (event_tx, event_rx) = mpsc::channel();
    let (stop_tx, stop_rx) = tokio_mpsc::unbounded_channel();
    let (outgoing_tx, outgoing_rx) = tokio_mpsc::unbounded_channel();
    let shared = Arc::new(SharedState {
        pending_start: Mutex::new(None),
        outgoing: outgoing_tx,
        stop: stop_tx,
    });

    let worker_shared = shared.clone();
    let worker = match thread::Builder::new()
        .name("nictus-agent-bridge".to_owned())
        .spawn(move || run_worker(worker_shared, event_tx, stop_rx, outgoing_rx))
    {
        Ok(worker) => worker,
        Err(_) => return NictusAgentBridgeStatus::InternalError,
    };

    let client = Box::new(NictusAgentBridgeClient {
        shared,
        events: event_rx,
        worker: Some(worker),
    });

    unsafe {
        *out_client = Box::into_raw(client);
    }

    NictusAgentBridgeStatus::Ok
}

/// Waits for the next bridge event.
///
/// A successful call transfers ownership of the event payload to the caller,
/// who must free it with [`nictus_agent_bridge_event_free`].
///
/// # Safety
///
/// `client` must be a live handle and `out_event` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_agent_bridge_client_poll(
    client: *mut NictusAgentBridgeClient,
    out_event: *mut NictusAgentBridgeEvent,
    timeout_ms: u32,
) -> NictusAgentBridgeStatus {
    let Some(client) = (unsafe { client.as_ref() }) else {
        return NictusAgentBridgeStatus::InvalidArgument;
    };

    if out_event.is_null() {
        return NictusAgentBridgeStatus::InvalidArgument;
    }

    unsafe {
        *out_event = NictusAgentBridgeEvent::default();
    }

    let event = if timeout_ms == 0 {
        client.events.try_recv().map_err(|error| match error {
            mpsc::TryRecvError::Empty => RecvTimeoutError::Timeout,
            mpsc::TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
        })
    } else {
        client
            .events
            .recv_timeout(Duration::from_millis(u64::from(timeout_ms)))
    };

    let event = match event {
        Ok(event) => event,
        Err(RecvTimeoutError::Timeout) => return NictusAgentBridgeStatus::Timeout,
        Err(RecvTimeoutError::Disconnected) => return NictusAgentBridgeStatus::Closed,
    };

    let size = event.payload.len();
    let payload = if size == 0 {
        ptr::null_mut()
    } else {
        Box::into_raw(event.payload.into_bytes().into_boxed_slice()) as *mut u8 as *mut c_char
    };

    unsafe {
        *out_event = NictusAgentBridgeEvent {
            kind: event.kind,
            payload,
            payload_size: size,
        };
    }

    NictusAgentBridgeStatus::Ok
}

/// Releases one payload returned by [`nictus_agent_bridge_client_poll`].
///
/// # Safety
///
/// `event` must be initialized as returned by
/// [`nictus_agent_bridge_client_poll`] and must not be freed twice.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_agent_bridge_event_free(event: *mut NictusAgentBridgeEvent) {
    let Some(event) = (unsafe { event.as_mut() }) else {
        return;
    };

    if !event.payload.is_null() {
        let bytes = ptr::slice_from_raw_parts_mut(event.payload.cast::<u8>(), event.payload_size);
        drop(unsafe { Box::from_raw(bytes) });
    }

    *event = NictusAgentBridgeEvent::default();
}

/// Completes the startup handshake after the host tried to open its session.
///
/// # Safety
///
/// `client` must be a live handle. `error` must be null or point to a valid
/// NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_agent_bridge_client_start_result(
    client: *mut NictusAgentBridgeClient,
    accepted: u8,
    error: *const c_char,
) -> NictusAgentBridgeStatus {
    let Some(client) = (unsafe { client.as_ref() }) else {
        return NictusAgentBridgeStatus::InvalidArgument;
    };

    let error = if error.is_null() {
        String::new()
    } else {
        match unsafe { CStr::from_ptr(error) }.to_str() {
            Ok(error) => error.to_owned(),
            Err(_) => return NictusAgentBridgeStatus::InvalidArgument,
        }
    };

    let Some(pending) = client.shared.pending_start.lock().take() else {
        return NictusAgentBridgeStatus::InvalidState;
    };

    let result = if accepted != 0 {
        Ok(())
    } else {
        Err(if error.is_empty() {
            "game rejected the session".to_owned()
        } else {
            error
        })
    };

    pending
        .send(result)
        .map_or(NictusAgentBridgeStatus::Closed, |_| {
            NictusAgentBridgeStatus::Ok
        })
}

/// Queues one remote WebRTC signal received from Core.
///
/// `signal_json` must be a JSON-encoded [`Signal`](crate::Signal).
///
/// # Safety
///
/// `client` must be a live handle and `signal_json` must be a valid
/// NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_agent_bridge_client_send_signal(
    client: *mut NictusAgentBridgeClient,
    signal_json: *const c_char,
) -> NictusAgentBridgeStatus {
    let Some(client) = (unsafe { client.as_ref() }) else {
        return NictusAgentBridgeStatus::InvalidArgument;
    };

    if signal_json.is_null() {
        return NictusAgentBridgeStatus::InvalidArgument;
    }

    let signal = match unsafe { CStr::from_ptr(signal_json) }
        .to_str()
        .ok()
        .and_then(|value| serde_json::from_str::<Signal>(value).ok())
    {
        Some(signal) => signal,
        None => return NictusAgentBridgeStatus::InvalidArgument,
    };

    client
        .shared
        .outgoing
        .send(Message::Signal(signal))
        .map_or(NictusAgentBridgeStatus::Closed, |_| {
            NictusAgentBridgeStatus::Ok
        })
}

/// Reports a Core session-state transition to the Agent.
///
/// # Safety
///
/// `client` must be a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_agent_bridge_client_send_state(
    client: *mut NictusAgentBridgeClient,
    state: u32,
) -> NictusAgentBridgeStatus {
    let Some(client) = (unsafe { client.as_ref() }) else {
        return NictusAgentBridgeStatus::InvalidArgument;
    };

    let state = match state {
        0 => MediaSessionState::New,
        1 => MediaSessionState::Connecting,
        2 => MediaSessionState::Connected,
        3 => MediaSessionState::Disconnected,
        4 => MediaSessionState::Failed,
        5 => MediaSessionState::Closed,
        _ => return NictusAgentBridgeStatus::InvalidArgument,
    };

    client
        .shared
        .outgoing
        .send(Message::StateChange(state))
        .map_or(NictusAgentBridgeStatus::Closed, |_| {
            NictusAgentBridgeStatus::Ok
        })
}

/// Reports a Core session error to the Agent.
///
/// # Safety
///
/// `client` must be a live handle and `message` must be a valid NUL-terminated
/// UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_agent_bridge_client_send_error(
    client: *mut NictusAgentBridgeClient,
    message: *const c_char,
) -> NictusAgentBridgeStatus {
    let Some(client) = (unsafe { client.as_ref() }) else {
        return NictusAgentBridgeStatus::InvalidArgument;
    };

    if message.is_null() {
        return NictusAgentBridgeStatus::InvalidArgument;
    }

    let Ok(message) = unsafe { CStr::from_ptr(message) }.to_str() else {
        return NictusAgentBridgeStatus::InvalidArgument;
    };

    client
        .shared
        .outgoing
        .send(Message::Error(message.to_owned()))
        .map_or(NictusAgentBridgeStatus::Closed, |_| {
            NictusAgentBridgeStatus::Ok
        })
}

/// Stops one bridge client and releases it.
///
/// # Safety
///
/// `client` must be null or a live handle returned by
/// [`nictus_agent_bridge_client_create`] that has not already been destroyed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_agent_bridge_client_destroy(client: *mut NictusAgentBridgeClient) {
    if !client.is_null() {
        drop(unsafe { Box::from_raw(client) });
    }
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<NictusAgentBridgeStatus>() == 4);
    assert!(std::mem::size_of::<NictusAgentBridgeEventKind>() == 4);
    assert!(std::mem::size_of::<NictusAgentBridgeEvent>() == 24);
};
