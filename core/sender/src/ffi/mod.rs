//! Stable raw-session C ABI used by engine integrations.

mod abi;
mod session;

use std::{
    ffi::{CString, c_void},
    ptr,
    sync::{Arc, LazyLock},
};

use parking_lot::Mutex;

use crate::{
    Nictus,
    ffi::abi::{
        ABI_VERSION, NativeSignalBacking, NictusCoreEvent, NictusCoreEventKind,
        NictusCoreInputEvent, NictusCoreObserver, NictusCoreOptions, NictusCoreSessionState,
        NictusCoreSignal, NictusCoreStatus, OPTION_USE_ADAPTER_LUID,
    },
    graphics::AdapterLuid,
    session::{MediaSessionState, Signal},
};

const DEFAULT_COMMAND_CAPACITY: usize = 64;

static ACTIVE_RUNTIMES: LazyLock<Mutex<usize>> = LazyLock::new(|| Mutex::new(0));

struct ProcessGuard;

impl ProcessGuard {
    fn acquire() -> Result<Self, NictusCoreStatus> {
        let mut active = ACTIVE_RUNTIMES.lock();
        if *active == 0 && !crate::initialize() {
            return Err(NictusCoreStatus::InternalError);
        }

        *active += 1;

        Ok(Self)
    }
}

impl Drop for ProcessGuard {
    fn drop(&mut self) {
        let mut active = ACTIVE_RUNTIMES.lock();
        *active = active.saturating_sub(1);
        if *active == 0 {
            crate::shutdown();
        }
    }
}

pub(super) struct RuntimeState {
    pub nictus: Arc<Nictus>,
    _process: ProcessGuard,
}

/// Opaque process-level SDK runtime.
pub struct NictusCoreRuntime {
    pub(super) state: Arc<RuntimeState>,
}

pub(super) struct CoreObserver {
    context: *mut c_void,
    callback: unsafe extern "C" fn(*mut c_void, *const NictusCoreEvent),
    lock: Mutex<()>,
}

// SAFETY: `CoreObserver` does not dereference the application-owned context.
// The FFI contract requires the context and callback to remain valid for every
// live session, and `emit` serializes all callback invocations through `lock`.
unsafe impl Send for CoreObserver {}

// SAFETY: shared references can only call `emit`, which serializes access to
// the callback and otherwise reads immutable fields.
unsafe impl Sync for CoreObserver {}

impl CoreObserver {
    fn emit(&self, event: EventPayload) {
        let _guard = self.lock.lock();
        let message = event
            .message
            .as_ref()
            .map(|message| message.replace('\0', "\\0"))
            .and_then(|message| CString::new(message).ok());

        let signal = event.signal.as_ref().map(NativeSignalBacking::from);
        let native = NictusCoreEvent {
            kind: event.kind,
            status: event.status,
            slot_id: event.slot_id,
            message: message
                .as_ref()
                .map_or(ptr::null(), |message| message.as_ptr()),
            input: event.input,
            state: event.state.unwrap_or_default(),
            signal: signal
                .as_ref()
                .map_or(NictusCoreSignal::default(), NativeSignalBacking::native),
            reserved: [0; 4],
        };

        // SAFETY: construction validated a non-null callback, and the observer
        // contract keeps `context` and `callback` valid for this session.
        unsafe {
            (self.callback)(self.context, &native);
        }
    }

    pub fn emit_error(&self, status: NictusCoreStatus, message: impl Into<String>) {
        self.emit(EventPayload::new(NictusCoreEventKind::Error, status).with_message(message));
    }
}

pub(super) struct EventPayload {
    kind: NictusCoreEventKind,
    status: NictusCoreStatus,
    slot_id: u64,
    message: Option<String>,
    input: NictusCoreInputEvent,
    state: Option<NictusCoreSessionState>,
    signal: Option<Signal>,
}

impl EventPayload {
    pub fn new(kind: NictusCoreEventKind, status: NictusCoreStatus) -> Self {
        Self {
            kind,
            status,
            slot_id: 0,
            message: None,
            input: NictusCoreInputEvent::default(),
            state: None,
            signal: None,
        }
    }

    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    pub fn with_input(mut self, input: NictusCoreInputEvent) -> Self {
        self.input = input;
        self
    }

    pub fn with_state(mut self, state: MediaSessionState) -> Self {
        self.state = Some(state.into());
        self
    }

    pub fn with_signal(mut self, signal: Signal) -> Self {
        self.signal = Some(signal);
        self
    }

    pub fn with_slot_id(mut self, slot_id: u64) -> Self {
        self.slot_id = slot_id;
        self
    }
}

pub(super) unsafe fn read_options(
    options: *const NictusCoreOptions,
) -> Result<(usize, Option<AdapterLuid>), NictusCoreStatus> {
    let Some(options) = (unsafe { options.as_ref() }) else {
        return Ok((DEFAULT_COMMAND_CAPACITY, None));
    };

    if options.struct_size < 24 {
        return Err(NictusCoreStatus::InvalidArgument);
    }

    let capacity = if options.command_capacity == 0 {
        DEFAULT_COMMAND_CAPACITY
    } else {
        options.command_capacity as usize
    };

    let adapter = (options.flags & OPTION_USE_ADAPTER_LUID != 0)
        .then(|| AdapterLuid::new(options.adapter_luid_low, options.adapter_luid_high));

    Ok((capacity, adapter))
}

pub(super) unsafe fn read_observer(
    observer: *const NictusCoreObserver,
) -> Result<Arc<CoreObserver>, NictusCoreStatus> {
    let Some(observer) = (unsafe { observer.as_ref() }) else {
        return Err(NictusCoreStatus::InvalidArgument);
    };

    if observer.struct_size < std::mem::size_of::<NictusCoreObserver>() as u32 {
        return Err(NictusCoreStatus::InvalidArgument);
    }

    let Some(callback) = observer.on_event else {
        return Err(NictusCoreStatus::InvalidArgument);
    };

    Ok(Arc::new(CoreObserver {
        context: observer.context,
        callback,
        lock: Mutex::new(()),
    }))
}

/// Returns the binary ABI version implemented by the loaded library.
#[unsafe(no_mangle)]
pub extern "C" fn nictus_core_get_abi_version() -> u32 {
    ABI_VERSION
}

/// Initializes runtime options with defaults.
///
/// A null pointer is ignored.
///
/// # Safety
///
/// `options` must be null or a valid, writable pointer to `NictusCoreOptions`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_options_init(options: *mut NictusCoreOptions) {
    if let Some(options) = unsafe { options.as_mut() } {
        *options = NictusCoreOptions {
            struct_size: std::mem::size_of::<NictusCoreOptions>() as u32,
            command_capacity: 0,
            flags: 0,
            reserved0: 0,
            adapter_luid_low: 0,
            adapter_luid_high: 0,
            reserved: [0; 2],
        };
    }
}

/// Creates the process-level Nictus media runtime.
///
/// The returned runtime owns process initialization. Dropping every runtime and
/// session shuts the SDK down.
///
/// `options` may be null to use defaults. On return, `out_runtime` is either a
/// new owned handle or null; it is also cleared when validation fails.
///
/// # Safety
///
/// If non-null, `options` must point to a valid readable `NictusCoreOptions`.
/// `out_runtime` must be a valid, writable pointer to a runtime-handle slot
/// that remains available for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_runtime_create(
    options: *const NictusCoreOptions,
    out_runtime: *mut *mut NictusCoreRuntime,
) -> NictusCoreStatus {
    if out_runtime.is_null() {
        return NictusCoreStatus::InvalidArgument;
    }

    unsafe {
        *out_runtime = ptr::null_mut();
    }

    let (_, adapter) = match unsafe { read_options(options) } {
        Ok(options) => options,
        Err(status) => return status,
    };

    let process = match ProcessGuard::acquire() {
        Ok(process) => process,
        Err(status) => return status,
    };

    let nictus = match adapter {
        Some(adapter) => Nictus::new_for_adapter(adapter),
        None => Nictus::new(),
    };

    let Ok(nictus) = nictus else {
        return NictusCoreStatus::InternalError;
    };

    let runtime = Box::new(NictusCoreRuntime {
        state: Arc::new(RuntimeState {
            nictus: Arc::new(nictus),
            _process: process,
        }),
    });

    unsafe {
        *out_runtime = Box::into_raw(runtime);
    }

    NictusCoreStatus::Ok
}

/// Destroys a runtime handle.
///
/// Sessions retain the shared runtime and process state until they are
/// destroyed.
///
/// A null pointer is ignored.
///
/// # Safety
///
/// `runtime` must be null or a live pointer returned by
/// [`nictus_core_runtime_create`] that has not already been destroyed.
/// Sessions created from the runtime may outlive this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nictus_core_runtime_destroy(runtime: *mut NictusCoreRuntime) {
    if !runtime.is_null() {
        unsafe {
            drop(Box::from_raw(runtime));
        }
    }
}
