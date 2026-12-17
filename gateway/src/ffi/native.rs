//! Native C ABI for the agent gateway role.

use std::{
    collections::{HashMap, VecDeque},
    ffi::{CString, c_char, c_void},
    io,
    ptr,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use futures_util::StreamExt;
use parking_lot::{Condvar, Mutex};
use serde::{Serialize, de::DeserializeOwned};
use tokio::{
    runtime::Runtime,
    sync::{
        Notify,
        mpsc::{Receiver, Sender, UnboundedReceiver, UnboundedSender, channel, unbounded_channel},
        oneshot,
        watch,
    },
};
use tokio_stream::wrappers::UnboundedReceiverStream;

use crate::{
    GatewayConnection,
    GatewayFault,
    Session,
    SessionFuture,
    SessionHandler,
    Signal,
    SignalInput,
    SignalOutput,
    VideoCapabilities,
    agent::{AgentClient, serve_agent_sessions},
    transport::Transport,
};

const ABI_VERSION: u32 = 3;
const JSON_API_VERSION: u32 = 2;
const DEFAULT_EVENT_CAPACITY: usize = 4096;
const TRANSPORT_QUEUE_CAPACITY: usize = 64;
const WAIT_FOREVER: i32 = -1;

/// Result of a local gateway operation or an asynchronous request.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum NictusGatewayStatus {
    /// The operation completed or the request was accepted.
    Ok = 0,
    /// A pointer, length, identifier, or JSON payload is invalid.
    InvalidArgument = 1,
    /// The handle is not in the state required by this operation.
    InvalidState = 2,
    /// The gateway handle or transport is closed.
    Closed = 3,
    /// The request or session was cancelled.
    Cancelled = 4,
    /// Event polling reached its timeout.
    Timeout = 5,
    /// The operation cannot make progress now.
    WouldBlock = 6,
    /// A bounded application event queue is full.
    QueueFull = 7,
    /// The remote gateway rejected or failed the request.
    RemoteError = 8,
    /// The remote endpoint violated the protocol.
    ProtocolError = 9,
    /// The gateway failed internally.
    InternalError = 10,
    /// The requested feature is unavailable.
    Unsupported = 11,
}

/// Common gateway handle options.
#[repr(C)]
pub struct NictusGatewayOptions {
    /// Size of this structure as passed by the caller.
    pub struct_size: u32,
    /// Maximum queued application events. Zero selects the library default.
    pub event_capacity: u32,
    /// Reserved for future ABI-compatible fields.
    pub reserved: [u64; 2],
}

/// Kinds of events delivered to the observer.
#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum NictusGatewayEventKind {
    /// Empty event.
    None = 0,
    /// Completion of a one-shot request or stream activation.
    RequestCompleted = 1,
    /// A agent session started.
    SessionOpened = 2,
    /// A WebRTC signaling payload arrived.
    SessionSignal = 3,
    /// A agent session ended.
    SessionClosed = 4,
    /// A long-lived request stopped.
    StreamClosed = 5,
}

/// One borrowed item delivered to the observer.
#[repr(C)]
pub struct NictusGatewayEvent {
    /// Event kind.
    pub kind: NictusGatewayEventKind,
    /// Event status.
    pub status: NictusGatewayStatus,
    /// Request that produced this event.
    pub request_id: u64,
    /// Opaque session token.
    pub session_id: u64,
    /// Event payload.
    pub data: *const u8,
    /// Payload size.
    pub data_size: u64,
    /// Optional NUL-terminated UTF-8 diagnostic.
    pub message: *const c_char,
    /// Private payload ownership storage.
    pub reserved: [u64; 4],
}

type EventCallback = unsafe extern "C" fn(*mut c_void, *const NictusGatewayEvent);
type TransportSendCallback =
    unsafe extern "C" fn(*mut c_void, *const u8, u64) -> NictusGatewayStatus;

/// Callback observer installed on a native agent handle.
#[repr(C)]
pub struct NictusGatewayObserver {
    /// Size of this structure as passed by the caller.
    pub struct_size: u32,
    /// Application callback context.
    pub context: *mut c_void,
    /// Event callback invoked on an internal gateway thread.
    pub on_event: Option<EventCallback>,
    /// Outbound transport callback.
    pub on_transport_send: Option<TransportSendCallback>,
}

struct AgentObserver {
    context: *mut c_void,
    on_event: EventCallback,
    on_transport_send: TransportSendCallback,
    callback_lock: Mutex<()>,
    resumed: Notify,
    closed: AtomicBool,
}

unsafe impl Send for AgentObserver {}

unsafe impl Sync for AgentObserver {}

impl AgentObserver {
    fn call_event(&self, event: &QueuedEvent) {
        let _callback = self.callback_lock.lock();
        let message = event
            .message
            .as_ref()
            .map(|message| message.replace('\0', "\\0"))
            .and_then(|message| CString::new(message).ok());

        let event = NictusGatewayEvent {
            kind: event.kind,
            status: event.status,
            request_id: event.request_id,
            session_id: event.session_id,
            data: if event.data.is_empty() {
                ptr::null()
            } else {
                event.data.as_ptr()
            },
            data_size: event.data.len() as u64,
            message: message
                .as_ref()
                .map_or(ptr::null(), |message| message.as_ptr()),
            reserved: [0; 4],
        };

        unsafe {
            (self.on_event)(self.context, &event);
        }
    }

    async fn send_transport(&self, data: &[u8]) -> io::Result<()> {
        loop {
            if self.closed.load(Ordering::Acquire) {
                return Err(io::Error::other("gateway agent is closed"));
            }

            let status = {
                let _callback = self.callback_lock.lock();

                if self.closed.load(Ordering::Acquire) {
                    return Err(io::Error::other("gateway agent is closed"));
                }

                unsafe { (self.on_transport_send)(self.context, data.as_ptr(), data.len() as u64) }
            };

            match status {
                NictusGatewayStatus::Ok => return Ok(()),
                NictusGatewayStatus::WouldBlock | NictusGatewayStatus::QueueFull => {
                    self.resumed.notified().await;
                }
                status => {
                    return Err(io::Error::other(format!(
                        "gateway transport observer failed: {status:?}"
                    )));
                }
            }
        }
    }

    fn resume(&self) {
        self.resumed.notify_one();
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.resumed.notify_one();
    }
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<NictusGatewayStatus>() == 4);
    assert!(std::mem::size_of::<NictusGatewayEventKind>() == 4);
    assert!(std::mem::size_of::<NictusGatewayOptions>() == 24);
    assert!(std::mem::size_of::<NictusGatewayObserver>() == 32);
    assert!(std::mem::size_of::<NictusGatewayEvent>() == 80);
};

#[derive(Clone)]
struct QueuedEvent {
    kind: NictusGatewayEventKind,
    status: NictusGatewayStatus,
    request_id: u64,
    session_id: u64,
    data: Vec<u8>,
    message: Option<String>,
}

impl QueuedEvent {
    fn new(kind: NictusGatewayEventKind, status: NictusGatewayStatus) -> Self {
        Self {
            kind,
            status,
            request_id: 0,
            session_id: 0,
            data: Vec::new(),
            message: None,
        }
    }

    fn request(kind: NictusGatewayEventKind, status: NictusGatewayStatus, request_id: u64) -> Self {
        let mut event = Self::new(kind, status);
        event.request_id = request_id;
        event
    }

    fn with_json<T>(mut self, value: &T) -> Self
    where
        T: Serialize + ?Sized,
    {
        match serde_json::to_vec(value) {
            Ok(json) => self.data = json,
            Err(error) => {
                self.status = NictusGatewayStatus::InternalError;
                self.message = Some(format!("failed to serialize event JSON: {error}"));
            }
        }

        self
    }
}

struct EventQueueInner {
    events: VecDeque<QueuedEvent>,
    capacity: usize,
    closed: bool,
}

struct EventQueue {
    inner: Mutex<EventQueueInner>,
    wake: Condvar,
    space: Notify,
    closed: watch::Sender<bool>,
}

enum PollResult {
    Event(QueuedEvent),
    Timeout,
    Closed,
}

impl EventQueue {
    fn new(capacity: usize) -> Self {
        Self {
            inner: Mutex::new(EventQueueInner {
                events: VecDeque::new(),
                capacity: capacity.max(1),
                closed: false,
            }),
            wake: Condvar::new(),
            space: Notify::new(),
            closed: watch::channel(false).0,
        }
    }

    async fn push_app(&self, event: QueuedEvent) -> NictusGatewayStatus {
        let mut closed = self.closed.subscribe();

        loop {
            let notified = self.space.notified();

            {
                let mut inner = self.inner.lock();

                if inner.closed {
                    return NictusGatewayStatus::Closed;
                }

                if inner.events.len() < inner.capacity {
                    inner.events.push_back(event);
                    self.wake.notify_all();

                    return NictusGatewayStatus::Ok;
                }
            }

            tokio::select! {
                _ = notified => {}
                result = closed.changed() => {
                    let _ = result;

                    return NictusGatewayStatus::Closed;
                }
            }
        }
    }

    fn push_app_force(&self, event: QueuedEvent) {
        let mut inner = self.inner.lock();

        if inner.closed {
            return;
        }

        inner.events.push_back(event);
        self.wake.notify_all();
    }

    fn poll(&self, timeout_ms: i32) -> PollResult {
        let deadline = if timeout_ms == WAIT_FOREVER {
            None
        } else {
            Some(
                Instant::now()
                    .checked_add(Duration::from_millis(timeout_ms.max(0) as u64))
                    .unwrap_or_else(Instant::now),
            )
        };
        let mut inner = self.inner.lock();

        loop {
            if let Some(event) = inner.events.pop_front() {
                self.space.notify_one();

                return PollResult::Event(event);
            }

            if inner.closed {
                return PollResult::Closed;
            }

            match deadline {
                Some(deadline) => {
                    let now = Instant::now();
                    if now >= deadline {
                        return PollResult::Timeout;
                    }

                    self.wake.wait_for(&mut inner, deadline - now);
                }
                None => self.wake.wait(&mut inner),
            }
        }
    }

    fn finish(&self) {
        let mut inner = self.inner.lock();
        inner.closed = true;
        self.wake.notify_all();
        self.space.notify_waiters();
        self.closed.send_replace(true);
    }
}

struct RuntimeLink<C> {
    commands: UnboundedSender<C>,
    input: Sender<TransportInput>,
    thread: thread::JoinHandle<()>,
}

#[derive(Clone, Copy)]
enum RequestKind {
    OneShot,
    Serve,
}

struct RequestState {
    kind: RequestKind,
    cancel: Mutex<Option<oneshot::Sender<()>>>,
    activated: AtomicBool,
    finished: AtomicBool,
}

impl RequestState {
    fn new(kind: RequestKind) -> Self {
        Self {
            kind,
            cancel: Mutex::new(None),
            activated: AtomicBool::new(false),
            finished: AtomicBool::new(false),
        }
    }

    fn activate(&self) {
        self.activated.store(true, Ordering::Release);
    }

    fn finish(&self) -> bool {
        !self.finished.swap(true, Ordering::AcqRel)
    }

    fn cancel(&self) {
        if let Some(cancel) = self.cancel.lock().take() {
            let _ = cancel.send(());
        }
    }
}

struct RequestTask {
    id: u64,
    state: Arc<RequestState>,
    cancel: oneshot::Receiver<()>,
}

struct Shared {
    queue: Arc<EventQueue>,
    requests: Mutex<HashMap<u64, Arc<RequestState>>>,
    next_request: AtomicU64,
    next_session: AtomicU64,
    closing: AtomicBool,
}

impl Shared {
    fn new(capacity: usize) -> Self {
        Self {
            queue: Arc::new(EventQueue::new(capacity)),
            requests: Mutex::new(HashMap::new()),
            next_request: AtomicU64::new(0),
            next_session: AtomicU64::new(0),
            closing: AtomicBool::new(false),
        }
    }

    fn request(&self, kind: RequestKind) -> Result<RequestTask, NictusGatewayStatus> {
        if self.closing.load(Ordering::Acquire) {
            return Err(NictusGatewayStatus::Closed);
        }

        let id = next_id(&self.next_request);
        let state = Arc::new(RequestState::new(kind));
        let (cancel, receiver) = oneshot::channel();

        *state.cancel.lock() = Some(cancel);
        self.requests.lock().insert(id, state.clone());

        if self.closing.load(Ordering::Acquire) {
            self.requests.lock().remove(&id);

            return Err(NictusGatewayStatus::Closed);
        }

        Ok(RequestTask {
            id,
            state,
            cancel: receiver,
        })
    }

    fn next_session_id(&self) -> u64 {
        next_id(&self.next_session)
    }
}

fn next_id(counter: &AtomicU64) -> u64 {
    loop {
        let id = counter.fetch_add(1, Ordering::Relaxed).wrapping_add(1);

        if id != 0 {
            return id;
        }
    }
}

struct TransportInput {
    data: Vec<u8>,
    close: bool,
}

struct ObserverTransport {
    observer: Arc<AgentObserver>,
    input: tokio::sync::Mutex<Receiver<TransportInput>>,
}

#[protorpc::async_trait]
impl Transport for ObserverTransport {
    async fn receive(&self) -> io::Result<Option<Vec<u8>>> {
        let mut input = self.input.lock().await;

        match input.recv().await {
            Some(input) if input.close => Ok(None),
            Some(input) => Ok(Some(input.data)),
            None => Ok(None),
        }
    }

    async fn send(&self, data: Vec<u8>) -> io::Result<()> {
        self.observer.send_transport(&data).await
    }
}

struct AgentSession {
    request_id: u64,
    output: UnboundedSender<Result<Signal, GatewayFault>>,
    close: Mutex<Option<oneshot::Sender<()>>>,
    terminal: Arc<Terminal>,
}

struct Terminal {
    finished: AtomicBool,
}

impl Terminal {
    fn new() -> Self {
        Self {
            finished: AtomicBool::new(false),
        }
    }

    fn finish(&self) -> bool {
        !self.finished.swap(true, Ordering::AcqRel)
    }
}

struct AgentCommand {
    operation: AgentOperation,
}

enum AgentOperation {
    Register {
        request: RequestTask,
        name: String,
        capabilities: VideoCapabilities,
    },
    SendHeartbeat {
        request: RequestTask,
    },
    UploadSnapshot {
        request: RequestTask,
        jpeg: Vec<u8>,
    },
    ServeSessions {
        request: RequestTask,
    },
    Shutdown,
}

#[derive(Clone)]
struct AgentRuntimeContext {
    shared: Arc<Shared>,
    sessions: Arc<Mutex<HashMap<u64, AgentSession>>>,
    connection: Option<Arc<GatewayConnection>>,
    agent_client: Arc<Mutex<Option<AgentClient>>>,
    registered: Arc<AtomicBool>,
    register_in_flight: Arc<AtomicBool>,
    serve_active: Arc<AtomicBool>,
    serve_request: Arc<AtomicU64>,
}

/// Opaque agent-side gateway handle.
#[repr(C)]
pub struct NictusGatewayAgent {
    shared: Arc<Shared>,
    sessions: Arc<Mutex<HashMap<u64, AgentSession>>>,
    runtime: Mutex<Option<RuntimeLink<AgentCommand>>>,
    observer: Arc<AgentObserver>,
    callback_thread: Mutex<Option<thread::JoinHandle<()>>>,
    agent_client: Arc<Mutex<Option<AgentClient>>>,
    registered: Arc<AtomicBool>,
    register_in_flight: Arc<AtomicBool>,
    serve_active: Arc<AtomicBool>,
    serve_request: Arc<AtomicU64>,
}

/// ABI implemented by this library.
#[unsafe(no_mangle)]
pub extern "C" fn nictus_gateway_get_abi_version() -> u32 {
    ABI_VERSION
}

/// JSON data contract implemented by this library.
#[unsafe(no_mangle)]
pub extern "C" fn nictus_gateway_get_json_api_version() -> u32 {
    JSON_API_VERSION
}

/// Initializes gateway options.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_gateway_options_init(options: *mut NictusGatewayOptions) {
    if let Some(options) = unsafe { options.as_mut() } {
        *options = NictusGatewayOptions {
            struct_size: size_of::<NictusGatewayOptions>() as u32,
            event_capacity: 0,
            reserved: [0; 2],
        };
    }
}

unsafe fn read_options(
    options: *const NictusGatewayOptions,
) -> Result<(usize, u32), NictusGatewayStatus> {
    let Some(options) = (unsafe { options.as_ref() }) else {
        return Ok((DEFAULT_EVENT_CAPACITY, 0));
    };

    if options.struct_size < 8 {
        return Err(NictusGatewayStatus::InvalidArgument);
    }

    let capacity = if options.event_capacity == 0 {
        DEFAULT_EVENT_CAPACITY
    } else {
        options.event_capacity as usize
    };

    Ok((capacity, options.event_capacity))
}

unsafe fn read_observer(
    observer: *const NictusGatewayObserver,
) -> Result<Arc<AgentObserver>, NictusGatewayStatus> {
    let Some(observer) = (unsafe { observer.as_ref() }) else {
        return Err(NictusGatewayStatus::InvalidArgument);
    };

    if observer.struct_size < 32 {
        return Err(NictusGatewayStatus::InvalidArgument);
    }

    let (Some(on_event), Some(on_transport_send)) = (observer.on_event, observer.on_transport_send)
    else {
        return Err(NictusGatewayStatus::InvalidArgument);
    };

    Ok(Arc::new(AgentObserver {
        context: observer.context,
        on_event,
        on_transport_send,
        callback_lock: Mutex::new(()),
        resumed: Notify::new(),
        closed: AtomicBool::new(false),
    }))
}

unsafe fn read_required_bytes<'a>(
    data: *const u8,
    size: u64,
    allow_empty: bool,
) -> Result<&'a [u8], NictusGatewayStatus> {
    if size > usize::MAX as u64 || (!allow_empty && size == 0) {
        return Err(NictusGatewayStatus::InvalidArgument);
    }

    if size != 0 && data.is_null() {
        return Err(NictusGatewayStatus::InvalidArgument);
    }

    Ok(if size == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(data, size as usize) }
    })
}

fn parse_utf8(bytes: &[u8]) -> Result<String, NictusGatewayStatus> {
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|_| NictusGatewayStatus::InvalidArgument)
}

fn parse_json<T>(bytes: &[u8]) -> Result<T, NictusGatewayStatus>
where
    T: DeserializeOwned,
{
    serde_json::from_slice(bytes).map_err(|_| NictusGatewayStatus::InvalidArgument)
}

async fn complete_request(
    shared: &Arc<Shared>,
    request: &RequestTask,
    status: NictusGatewayStatus,
    data: Vec<u8>,
    message: Option<String>,
) {
    if !request.state.finish() {
        return;
    }

    shared.requests.lock().remove(&request.id);

    let mut event =
        QueuedEvent::request(NictusGatewayEventKind::RequestCompleted, status, request.id);

    event.data = data;
    event.message = message;

    shared.queue.push_app(event).await;
}

async fn complete_json<T>(
    shared: &Arc<Shared>,
    request: &RequestTask,
    status: NictusGatewayStatus,
    value: &T,
    message: Option<String>,
) where
    T: Serialize + ?Sized,
{
    let data = serde_json::to_vec(value).unwrap_or_default();
    complete_request(shared, request, status, data, message).await;
}

async fn close_stream(
    shared: &Arc<Shared>,
    request: &RequestTask,
    status: NictusGatewayStatus,
    message: Option<String>,
) {
    if !request.state.finish() {
        return;
    }

    shared.requests.lock().remove(&request.id);

    let mut event = QueuedEvent::request(NictusGatewayEventKind::StreamClosed, status, request.id);
    event.message = message;

    shared.queue.push_app(event).await;
}

fn agent_send(handle: &NictusGatewayAgent, command: AgentCommand) -> NictusGatewayStatus {
    let runtime = handle.runtime.lock();
    let Some(runtime) = runtime.as_ref() else {
        return NictusGatewayStatus::InvalidState;
    };

    match runtime.commands.send(command) {
        Ok(()) => NictusGatewayStatus::Ok,
        Err(_) => NictusGatewayStatus::Closed,
    }
}

impl NictusGatewayAgent {
    fn start(&self) -> NictusGatewayStatus {
        if self.shared.closing.load(Ordering::Acquire) {
            return NictusGatewayStatus::Closed;
        }

        let mut runtime = self.runtime.lock();
        if runtime.is_some() {
            return NictusGatewayStatus::InvalidState;
        }

        let tokio_runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(_) => return NictusGatewayStatus::InternalError,
        };

        let (commands, command_receiver) = unbounded_channel();
        let (input, input_receiver) = channel(TRANSPORT_QUEUE_CAPACITY);
        let context = AgentRuntimeContext {
            shared: self.shared.clone(),
            sessions: self.sessions.clone(),
            connection: None,
            agent_client: self.agent_client.clone(),
            registered: self.registered.clone(),
            register_in_flight: self.register_in_flight.clone(),
            serve_active: self.serve_active.clone(),
            serve_request: self.serve_request.clone(),
        };

        let callback_thread = {
            let queue = self.shared.queue.clone();
            let observer = self.observer.clone();

            thread::Builder::new()
                .name("nictus-gateway-observer".to_owned())
                .spawn(move || {
                    loop {
                        match queue.poll(WAIT_FOREVER) {
                            PollResult::Event(event) => observer.call_event(&event),
                            PollResult::Timeout => {}
                            PollResult::Closed => break,
                        }
                    }
                })
        };

        let callback_thread = match callback_thread {
            Ok(callback_thread) => callback_thread,
            Err(_) => return NictusGatewayStatus::InternalError,
        };

        let observer = self.observer.clone();
        let worker = thread::Builder::new()
            .name("nictus-gateway-agent".to_owned())
            .spawn(move || {
                run_agent_worker(
                    tokio_runtime,
                    command_receiver,
                    input_receiver,
                    context,
                    observer,
                );
            });

        let worker = match worker {
            Ok(worker) => worker,
            Err(_) => {
                self.shared.queue.finish();
                let _ = callback_thread.join();

                return NictusGatewayStatus::InternalError;
            }
        };

        *runtime = Some(RuntimeLink {
            commands,
            input,
            thread: worker,
        });
        *self.callback_thread.lock() = Some(callback_thread);

        NictusGatewayStatus::Ok
    }

    fn receive(&self, data: &[u8]) -> NictusGatewayStatus {
        if self.shared.closing.load(Ordering::Acquire) {
            return NictusGatewayStatus::Closed;
        }

        let runtime = self.runtime.lock();
        let Some(runtime) = runtime.as_ref() else {
            return NictusGatewayStatus::InvalidState;
        };

        match runtime.input.try_send(TransportInput {
            data: data.to_vec(),
            close: false,
        }) {
            Ok(()) => NictusGatewayStatus::Ok,
            Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => NictusGatewayStatus::QueueFull,
            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => NictusGatewayStatus::Closed,
        }
    }

    fn transport_closed(&self) -> NictusGatewayStatus {
        if self.shared.closing.load(Ordering::Acquire) {
            return NictusGatewayStatus::Closed;
        }

        let runtime = self.runtime.lock();
        let Some(runtime) = runtime.as_ref() else {
            return NictusGatewayStatus::InvalidState;
        };

        match runtime.input.try_send(TransportInput {
            data: Vec::new(),
            close: true,
        }) {
            Ok(()) => NictusGatewayStatus::Ok,
            Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => NictusGatewayStatus::QueueFull,
            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => NictusGatewayStatus::Closed,
        }
    }

    fn close(&self) {
        if self.shared.closing.swap(true, Ordering::AcqRel) {
            return;
        }

        self.serve_active.store(false, Ordering::Release);
        self.serve_request.store(0, Ordering::Release);
        close_agent_sessions(self, NictusGatewayStatus::Cancelled);
        close_requests(&self.shared, NictusGatewayStatus::Cancelled);
        self.observer.close();
        drop(self.observer.callback_lock.lock());
        self.shared.queue.finish();

        let callback = self.callback_thread.lock().take();
        if let Some(callback) = callback {
            let _ = callback.join();
        }

        if let Some(runtime) = self.runtime.lock().as_ref() {
            let _ = runtime.commands.send(AgentCommand {
                operation: AgentOperation::Shutdown,
            });
            let _ = runtime.input.try_send(TransportInput {
                data: Vec::new(),
                close: true,
            });
        }
    }

    fn destroy(&mut self) {
        self.close();

        let worker = self.runtime.get_mut().take().map(|runtime| runtime.thread);
        if let Some(worker) = worker {
            let _ = worker.join();
        }
    }
}

fn close_requests(shared: &Shared, status: NictusGatewayStatus) {
    let requests = {
        let mut requests = shared.requests.lock();
        requests.drain().collect::<Vec<_>>()
    };

    for (request_id, request) in requests {
        request.cancel();

        let (kind, status) = match request.kind {
            RequestKind::OneShot => (NictusGatewayEventKind::RequestCompleted, status),
            RequestKind::Serve => (
                if request.activated.load(Ordering::Acquire) {
                    NictusGatewayEventKind::StreamClosed
                } else {
                    NictusGatewayEventKind::RequestCompleted
                },
                status,
            ),
        };

        if request.finish() {
            shared
                .queue
                .push_app_force(QueuedEvent::request(kind, status, request_id));
        }
    }
}

fn close_agent_sessions(handle: &NictusGatewayAgent, status: NictusGatewayStatus) {
    let sessions = {
        let mut sessions = handle.sessions.lock();
        sessions.drain().collect::<Vec<_>>()
    };

    for (session_id, session) in sessions {
        if let Some(close) = session.close.lock().take() {
            let _ = close.send(());
        }

        if !session.terminal.finish() {
            continue;
        }

        let mut event = QueuedEvent::request(
            NictusGatewayEventKind::SessionClosed,
            status,
            session.request_id,
        );

        event.session_id = session_id;
        handle.shared.queue.push_app_force(event);
    }
}

fn run_agent_worker(
    runtime: Runtime,
    mut commands: UnboundedReceiver<AgentCommand>,
    input: Receiver<TransportInput>,
    mut context: AgentRuntimeContext,
    observer: Arc<AgentObserver>,
) {
    runtime.block_on(async move {
        let connection = match GatewayConnection::client(ObserverTransport {
            observer,
            input: tokio::sync::Mutex::new(input),
        }) {
            Ok(connection) => Arc::new(connection),
            Err(_) => {
                context.shared.queue.finish();

                return;
            }
        };

        context.connection = Some(connection.clone());
        let agent_sessions = Arc::new(AgentSessions {
            shared: context.shared.clone(),
            sessions: context.sessions.clone(),
            serve_active: context.serve_active.clone(),
            serve_request: context.serve_request.clone(),
        });

        let mut agent_task = tokio::spawn(serve_agent_sessions(connection.clone(), agent_sessions));
        let closed = connection.closed();
        tokio::pin!(closed);

        loop {
            tokio::select! {
                _ = &mut closed => {
                    break;
                }
                result = &mut agent_task => {
                    let _ = result;
                    break;
                }
                command = commands.recv() => {
                    let Some(command) = command else {
                        break;
                    };

                    match command.operation {
                        AgentOperation::Shutdown => break,
                        AgentOperation::Register {
                            request,
                            name,
                            capabilities,
                        } => {
                            spawn_agent_register(
                                context.clone(),
                                request,
                                name,
                                capabilities,
                            );
                        }
                        AgentOperation::SendHeartbeat { request } => {
                            spawn_agent_heartbeat(
                                context.clone(),
                                request,
                            );
                        }
                        AgentOperation::UploadSnapshot { request, jpeg } => {
                            spawn_agent_snapshot(
                                context.clone(),
                                request,
                                jpeg,
                            );
                        }
                        AgentOperation::ServeSessions { request } => {
                            spawn_agent_serve(
                                context.clone(),
                                request,
                            );
                        }
                    }
                }
            }
        }

        agent_task.abort();
        connection.close();
        context.serve_active.store(false, Ordering::Release);
        context.serve_request.store(0, Ordering::Release);
        context.shared.queue.finish();
    });
}

fn spawn_agent_register(
    context: AgentRuntimeContext,
    mut request: RequestTask,
    name: String,
    capabilities: VideoCapabilities,
) {
    tokio::spawn(async move {
        let Some(connection) = context.connection.clone() else {
            complete_request(
                &context.shared,
                &request,
                NictusGatewayStatus::InternalError,
                Vec::new(),
                Some("gateway transport is unavailable".to_owned()),
            )
            .await;

            return;
        };

        let result = tokio::select! {
            _ = &mut request.cancel => {
                context.register_in_flight.store(false, Ordering::Release);
                complete_request(
                    &context.shared,
                    &request,
                    NictusGatewayStatus::Cancelled,
                    Vec::new(),
                    None,
                ).await;
                return;
            }
            result = AgentClient::register(&connection, name, capabilities) => result,
        };

        match result {
            Ok(client) => {
                let agent_id = client.agent_id().to_owned();
                *context.agent_client.lock() = Some(client);
                context.registered.store(true, Ordering::Release);
                context.register_in_flight.store(false, Ordering::Release);
                complete_json(
                    &context.shared,
                    &request,
                    NictusGatewayStatus::Ok,
                    &serde_json::json!({ "agentId": agent_id }),
                    None,
                )
                .await;
            }
            Err(error) => {
                context.register_in_flight.store(false, Ordering::Release);
                complete_request(
                    &context.shared,
                    &request,
                    NictusGatewayStatus::RemoteError,
                    Vec::new(),
                    Some(format!("{error:#}")),
                )
                .await;
            }
        }
    });
}

fn spawn_agent_heartbeat(context: AgentRuntimeContext, mut request: RequestTask) {
    tokio::spawn(async move {
        let Some(client) = context.agent_client.lock().clone() else {
            complete_request(
                &context.shared,
                &request,
                NictusGatewayStatus::InvalidState,
                Vec::new(),
                Some("agent is not registered".to_owned()),
            )
            .await;

            return;
        };

        let result = tokio::select! {
            _ = &mut request.cancel => {
                complete_request(
                    &context.shared,
                    &request,
                    NictusGatewayStatus::Cancelled,
                    Vec::new(),
                    None,
                ).await;
                return;
            }
            result = client.send_heartbeat() => result,
        };

        match result {
            Ok(()) => {
                complete_json(
                    &context.shared,
                    &request,
                    NictusGatewayStatus::Ok,
                    &serde_json::Value::Null,
                    None,
                )
                .await;
            }
            Err(error) => {
                complete_request(
                    &context.shared,
                    &request,
                    NictusGatewayStatus::RemoteError,
                    Vec::new(),
                    Some(format!("{error:#}")),
                )
                .await;
            }
        }
    });
}

fn spawn_agent_snapshot(context: AgentRuntimeContext, mut request: RequestTask, jpeg: Vec<u8>) {
    tokio::spawn(async move {
        let Some(client) = context.agent_client.lock().clone() else {
            complete_request(
                &context.shared,
                &request,
                NictusGatewayStatus::InvalidState,
                Vec::new(),
                Some("agent is not registered".to_owned()),
            )
            .await;

            return;
        };

        let result = tokio::select! {
            _ = &mut request.cancel => {
                complete_request(
                    &context.shared,
                    &request,
                    NictusGatewayStatus::Cancelled,
                    Vec::new(),
                    None,
                ).await;
                return;
            }
            result = client.upload_snapshot(jpeg) => result,
        };

        match result {
            Ok(revision) => {
                complete_json(
                    &context.shared,
                    &request,
                    NictusGatewayStatus::Ok,
                    &serde_json::json!({ "revision": revision }),
                    None,
                )
                .await;
            }
            Err(error) => {
                complete_request(
                    &context.shared,
                    &request,
                    NictusGatewayStatus::RemoteError,
                    Vec::new(),
                    Some(format!("{error:#}")),
                )
                .await;
            }
        }
    });
}

fn spawn_agent_serve(context: AgentRuntimeContext, mut request: RequestTask) {
    tokio::spawn(async move {
        request.state.activate();
        let activation = QueuedEvent::request(
            NictusGatewayEventKind::RequestCompleted,
            NictusGatewayStatus::Ok,
            request.id,
        )
        .with_json(&serde_json::Value::Null);
        context.shared.queue.push_app(activation).await;

        tokio::select! {
            _ = &mut request.cancel => {}
            _ = std::future::pending::<()>() => {}
        }

        context.serve_active.store(false, Ordering::Release);
        context.serve_request.store(0, Ordering::Release);

        let sessions = {
            let mut sessions = context.sessions.lock();
            sessions.drain().collect::<Vec<_>>()
        };

        for (session_id, session) in sessions {
            if let Some(close) = session.close.lock().take() {
                let _ = close.send(());
            }

            if session.terminal.finish() {
                let mut event = QueuedEvent::request(
                    NictusGatewayEventKind::SessionClosed,
                    NictusGatewayStatus::Cancelled,
                    session.request_id,
                );
                event.session_id = session_id;
                context.shared.queue.push_app(event).await;
            }
        }

        close_stream(
            &context.shared,
            &request,
            NictusGatewayStatus::Cancelled,
            None,
        )
        .await;
    });
}

struct AgentSessions {
    shared: Arc<Shared>,
    sessions: Arc<Mutex<HashMap<u64, AgentSession>>>,
    serve_active: Arc<AtomicBool>,
    serve_request: Arc<AtomicU64>,
}

impl SessionHandler for AgentSessions {
    fn on_session(&self, session: Session, input: SignalInput) -> SessionFuture {
        let shared = self.shared.clone();
        let sessions = self.sessions.clone();
        let request_id = self.serve_request.load(Ordering::Acquire);
        let session_id = shared.next_session_id();
        let terminal = Arc::new(Terminal::new());
        let (output, receiver) = unbounded_channel();
        let (close, close_receiver) = oneshot::channel();

        {
            let mut sessions = sessions.lock();

            if !self.serve_active.load(Ordering::Acquire) {
                return Box::pin(async { Err(GatewayFault::new("session serving is not active")) });
            }

            sessions.insert(
                session_id,
                AgentSession {
                    request_id,
                    output: output.clone(),
                    close: Mutex::new(Some(close)),
                    terminal: terminal.clone(),
                },
            );
        }

        Box::pin(async move {
            let mut opened = QueuedEvent::request(
                NictusGatewayEventKind::SessionOpened,
                NictusGatewayStatus::Ok,
                request_id,
            );

            opened.session_id = session_id;
            opened = opened.with_json(&session);
            shared.queue.push_app(opened).await;

            tokio::spawn(run_agent_session(
                shared,
                sessions,
                session_id,
                request_id,
                terminal,
                input,
                close_receiver,
            ));

            Ok(Box::pin(UnboundedReceiverStream::new(receiver)) as SignalOutput)
        })
    }
}

async fn run_agent_session(
    shared: Arc<Shared>,
    sessions: Arc<Mutex<HashMap<u64, AgentSession>>>,
    session_id: u64,
    request_id: u64,
    terminal: Arc<Terminal>,
    mut input: SignalInput,
    mut close: oneshot::Receiver<()>,
) {
    let mut status = NictusGatewayStatus::Ok;
    loop {
        tokio::select! {
            _ = &mut close => {
                status = NictusGatewayStatus::Cancelled;
                break;
            }
            signal = input.next() => {
                match signal {
                    Some(signal) => {
                        let mut event = QueuedEvent::request(
                            NictusGatewayEventKind::SessionSignal,
                            NictusGatewayStatus::Ok,
                            request_id,
                        );

                        event.session_id = session_id;
                        event = event.with_json(&signal);
                        shared.queue.push_app(event).await;
                    }
                    None => break,
                }
            }
        }
    }

    sessions.lock().remove(&session_id);

    if terminal.finish() {
        let mut event =
            QueuedEvent::request(NictusGatewayEventKind::SessionClosed, status, request_id);

        event.session_id = session_id;
        shared.queue.push_app(event).await;
    }
}

/// Creates a agent-side gateway handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_gateway_agent_create(
    options: *const NictusGatewayOptions,
    observer: *const NictusGatewayObserver,
    out_agent: *mut *mut NictusGatewayAgent,
) -> NictusGatewayStatus {
    let Some(out_agent) = (unsafe { out_agent.as_mut() }) else {
        return NictusGatewayStatus::InvalidArgument;
    };

    *out_agent = ptr::null_mut();

    let Ok((capacity, _)) = (unsafe { read_options(options) }) else {
        return NictusGatewayStatus::InvalidArgument;
    };

    let Ok(observer) = (unsafe { read_observer(observer) }) else {
        return NictusGatewayStatus::InvalidArgument;
    };

    let agent = Box::new(NictusGatewayAgent {
        shared: Arc::new(Shared::new(capacity)),
        sessions: Arc::new(Mutex::new(HashMap::new())),
        runtime: Mutex::new(None),
        observer,
        callback_thread: Mutex::new(None),
        agent_client: Arc::new(Mutex::new(None)),
        registered: Arc::new(AtomicBool::new(false)),
        register_in_flight: Arc::new(AtomicBool::new(false)),
        serve_active: Arc::new(AtomicBool::new(false)),
        serve_request: Arc::new(AtomicU64::new(0)),
    });

    *out_agent = Box::into_raw(agent);

    NictusGatewayStatus::Ok
}

/// Destroys a agent-side gateway handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_gateway_agent_destroy(agent: *mut NictusGatewayAgent) {
    if agent.is_null() {
        return;
    }

    let mut agent = unsafe { Box::from_raw(agent) };
    agent.destroy();
}

/// Starts a agent-side gateway worker.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_gateway_agent_start(
    agent: *mut NictusGatewayAgent,
) -> NictusGatewayStatus {
    let Some(agent) = (unsafe { agent.as_ref() }) else {
        return NictusGatewayStatus::InvalidArgument;
    };

    agent.start()
}

/// Supplies inbound transport bytes to a agent-side gateway.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_gateway_agent_receive(
    agent: *mut NictusGatewayAgent,
    data: *const u8,
    data_size: u64,
) -> NictusGatewayStatus {
    let Some(agent) = (unsafe { agent.as_ref() }) else {
        return NictusGatewayStatus::InvalidArgument;
    };

    let Ok(data) = (unsafe { read_required_bytes(data, data_size, true) }) else {
        return NictusGatewayStatus::InvalidArgument;
    };

    agent.receive(data)
}

/// Reports agent transport EOF.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_gateway_agent_transport_closed(
    agent: *mut NictusGatewayAgent,
) -> NictusGatewayStatus {
    let Some(agent) = (unsafe { agent.as_ref() }) else {
        return NictusGatewayStatus::InvalidArgument;
    };

    agent.transport_closed()
}

/// Closes a agent-side gateway handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_gateway_agent_close(agent: *mut NictusGatewayAgent) {
    if let Some(agent) = unsafe { agent.as_ref() } {
        agent.close();
    }
}

/// Resumes outbound transport delivery after `WouldBlock` or `QueueFull`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_gateway_agent_resume_transport(
    agent: *mut NictusGatewayAgent,
) -> NictusGatewayStatus {
    let Some(agent) = (unsafe { agent.as_ref() }) else {
        return NictusGatewayStatus::InvalidArgument;
    };

    if agent.shared.closing.load(Ordering::Acquire) {
        return NictusGatewayStatus::Closed;
    }

    agent.observer.resume();

    NictusGatewayStatus::Ok
}

/// Cancels one agent request.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_gateway_agent_cancel_request(
    agent: *mut NictusGatewayAgent,
    request_id: u64,
) -> NictusGatewayStatus {
    let Some(agent) = (unsafe { agent.as_ref() }) else {
        return NictusGatewayStatus::InvalidArgument;
    };

    let Some(request) = agent.shared.requests.lock().get(&request_id).cloned() else {
        return NictusGatewayStatus::InvalidState;
    };

    request.cancel();

    NictusGatewayStatus::Ok
}

/// Registers a agent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_gateway_agent_register(
    agent: *mut NictusGatewayAgent,
    name: *const u8,
    name_size: u64,
    capabilities_json: *const u8,
    capabilities_json_size: u64,
    out_request_id: *mut u64,
) -> NictusGatewayStatus {
    let Some(out_request_id) = (unsafe { out_request_id.as_mut() }) else {
        return NictusGatewayStatus::InvalidArgument;
    };

    *out_request_id = 0;
    let Some(agent) = (unsafe { agent.as_ref() }) else {
        return NictusGatewayStatus::InvalidArgument;
    };

    if agent.registered.load(Ordering::Acquire) {
        return NictusGatewayStatus::InvalidState;
    }

    if agent
        .register_in_flight
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return NictusGatewayStatus::InvalidState;
    }

    let result = (|| {
        let name = unsafe { read_required_bytes(name, name_size, false) }?;
        let name = parse_utf8(name)?;
        let capabilities =
            unsafe { read_required_bytes(capabilities_json, capabilities_json_size, false) }?;
        let capabilities = parse_json::<VideoCapabilities>(capabilities)?;

        Ok::<_, NictusGatewayStatus>((name, capabilities))
    })();

    let (name, capabilities) = match result {
        Ok(result) => result,
        Err(status) => {
            agent.register_in_flight.store(false, Ordering::Release);
            return status;
        }
    };

    let request = match agent.shared.request(RequestKind::OneShot) {
        Ok(request) => request,
        Err(status) => {
            agent.register_in_flight.store(false, Ordering::Release);
            return status;
        }
    };

    let request_id = request.id;
    let status = agent_send(
        agent,
        AgentCommand {
            operation: AgentOperation::Register {
                request,
                name,
                capabilities,
            },
        },
    );

    if status != NictusGatewayStatus::Ok {
        agent.shared.requests.lock().remove(&request_id);
        agent.register_in_flight.store(false, Ordering::Release);
        return status;
    }

    *out_request_id = request_id;

    NictusGatewayStatus::Ok
}

/// Sends one agent heartbeat.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_gateway_agent_send_heartbeat(
    agent: *mut NictusGatewayAgent,
    out_request_id: *mut u64,
) -> NictusGatewayStatus {
    let Some(agent_ref) = (unsafe { agent.as_ref() }) else {
        return NictusGatewayStatus::InvalidArgument;
    };

    if !agent_ref.registered.load(Ordering::Acquire) {
        return NictusGatewayStatus::InvalidState;
    }

    submit_agent(agent, out_request_id, RequestKind::OneShot, |request| {
        AgentCommand {
            operation: AgentOperation::SendHeartbeat { request },
        }
    })
}

/// Uploads one agent preview snapshot.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_gateway_agent_upload_snapshot(
    agent: *mut NictusGatewayAgent,
    jpeg: *const u8,
    jpeg_size: u64,
    out_request_id: *mut u64,
) -> NictusGatewayStatus {
    let Some(agent_ref) = (unsafe { agent.as_ref() }) else {
        return NictusGatewayStatus::InvalidArgument;
    };

    if !agent_ref.registered.load(Ordering::Acquire) {
        return NictusGatewayStatus::InvalidState;
    }

    let Ok(jpeg) = (unsafe { read_required_bytes(jpeg, jpeg_size, false) }) else {
        return NictusGatewayStatus::InvalidArgument;
    };

    let jpeg = jpeg.to_vec();
    submit_agent(agent, out_request_id, RequestKind::OneShot, |request| {
        AgentCommand {
            operation: AgentOperation::UploadSnapshot { request, jpeg },
        }
    })
}

/// Starts serving agent sessions.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_gateway_agent_serve_sessions(
    agent: *mut NictusGatewayAgent,
    out_request_id: *mut u64,
) -> NictusGatewayStatus {
    let Some(out_request_id) = (unsafe { out_request_id.as_mut() }) else {
        return NictusGatewayStatus::InvalidArgument;
    };

    *out_request_id = 0;
    let Some(agent_ref) = (unsafe { agent.as_ref() }) else {
        return NictusGatewayStatus::InvalidArgument;
    };

    if !agent_ref.registered.load(Ordering::Acquire) {
        return NictusGatewayStatus::InvalidState;
    }

    let request = match agent_ref.shared.request(RequestKind::Serve) {
        Ok(request) => request,
        Err(status) => return status,
    };

    let request_id = request.id;
    agent_ref.serve_request.store(request_id, Ordering::Release);

    if agent_ref
        .serve_active
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        agent_ref.shared.requests.lock().remove(&request_id);
        agent_ref.serve_request.store(0, Ordering::Release);

        return NictusGatewayStatus::InvalidState;
    }

    let status = agent_send(
        agent_ref,
        AgentCommand {
            operation: AgentOperation::ServeSessions { request },
        },
    );

    if status != NictusGatewayStatus::Ok {
        agent_ref.shared.requests.lock().remove(&request_id);
        agent_ref.serve_active.store(false, Ordering::Release);
        agent_ref.serve_request.store(0, Ordering::Release);
        return status;
    }

    *out_request_id = request_id;

    NictusGatewayStatus::Ok
}

fn submit_agent<F>(
    agent: *mut NictusGatewayAgent,
    out_request_id: *mut u64,
    kind: RequestKind,
    command: F,
) -> NictusGatewayStatus
where
    F: FnOnce(RequestTask) -> AgentCommand,
{
    let Some(out_request_id) = (unsafe { out_request_id.as_mut() }) else {
        return NictusGatewayStatus::InvalidArgument;
    };

    *out_request_id = 0;
    let Some(agent) = (unsafe { agent.as_ref() }) else {
        return NictusGatewayStatus::InvalidArgument;
    };

    let request = match agent.shared.request(kind) {
        Ok(request) => request,
        Err(status) => return status,
    };

    let request_id = request.id;
    let status = agent_send(agent, command(request));

    if status != NictusGatewayStatus::Ok {
        agent.shared.requests.lock().remove(&request_id);
        return status;
    }

    *out_request_id = request_id;

    NictusGatewayStatus::Ok
}

/// Sends a agent session signal.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_gateway_agent_session_send(
    agent: *mut NictusGatewayAgent,
    session_id: u64,
    signal_json: *const u8,
    signal_json_size: u64,
) -> NictusGatewayStatus {
    let Some(agent) = (unsafe { agent.as_ref() }) else {
        return NictusGatewayStatus::InvalidArgument;
    };

    let Ok(signal) = (unsafe { read_required_bytes(signal_json, signal_json_size, false) }) else {
        return NictusGatewayStatus::InvalidArgument;
    };

    let Ok(signal) = parse_json::<Signal>(signal) else {
        return NictusGatewayStatus::InvalidArgument;
    };

    let output = {
        let sessions = agent.sessions.lock();
        let Some(session) = sessions.get(&session_id) else {
            return NictusGatewayStatus::InvalidState;
        };

        session.output.clone()
    };

    match output.send(Ok(signal)) {
        Ok(()) => NictusGatewayStatus::Ok,
        Err(_) => NictusGatewayStatus::Closed,
    }
}

/// Closes one agent session.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_gateway_agent_session_close(
    agent: *mut NictusGatewayAgent,
    session_id: u64,
) -> NictusGatewayStatus {
    let Some(agent) = (unsafe { agent.as_ref() }) else {
        return NictusGatewayStatus::InvalidArgument;
    };

    let sessions = agent.sessions.lock();
    let Some(session) = sessions.get(&session_id) else {
        return NictusGatewayStatus::InvalidState;
    };

    let close = session.close.lock().take();
    match close {
        Some(close) => {
            let _ = close.send(());
            NictusGatewayStatus::Ok
        }
        None => NictusGatewayStatus::Closed,
    }
}
