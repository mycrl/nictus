# Native Instance and Lifecycle

> `Runtime` owns process-wide native services, while `Nictus` owns the shared GPU device and creates sender and receiver sessions.

## Read This When

Read this page before changing SDK startup, adapter selection, GPU ownership, multiple-session behavior, or shutdown.

## Responsibilities

| Type or function   | Responsibility                                           |
| ------------------ | -------------------------------------------------------- |
| `Runtime`          | Initialize librtc once and release it on final drop         |
| `RuntimeError`     | Report duplicate, closed, or initialization failures        |
| `AdapterSelection` | Choose how D3D11 device placement is decided                |
| `Nictus`           | Own the shared `Arc<Graphics>` and create sender/receiver sessions |

## Source Map

| Item                                | Path                              |
| ----------------------------------- | --------------------------------- |
| Public lifecycle                    | `core/src/lib.rs`          |
| librtc initialization and ABI check | `core/src/rtc/mod.rs` |
| Adapter selection                   | `core/src/graphics/adapter.rs` |
| Encoder catalog                     | `core/src/codec/catalog.rs` |
| Shared graphics                     | `core/src/graphics/mod.rs`      |

## Design

### Process Initialization

`Runtime` uses a three-state process-wide `AtomicU8` (`uninitialized`, `active`, `closed`):

1. `Runtime::new()` transitions `uninitialized -> active`.
2. It validates the librtc ABI and initializes librtc.
3. It installs FFmpeg and WebRTC log handlers.
4. Dropping the final runtime owner transitions `active -> closed`, removes log hooks, and shuts librtc down.

WinRT is initialized per live WGC capture thread rather than by `Runtime::new()`. This keeps the caller's COM apartment unchanged and allows UI event loops to initialize an STA.

Initialization failures return `RuntimeError` and leave the process runtime closed. A second live runtime returns `RuntimeError::AlreadyActive`; creation after shutdown returns `RuntimeError::Closed`, because librtc is not safe to reinitialize.

### Adapter Selection

`graphics::adapter::AdapterSelection` supports four policies:

| Policy          | Behavior                                                                               |
| --------------- | -------------------------------------------------------------------------------------- |
| `Auto`          | Choose the non-software adapter with the most dedicated video memory                   |
| `SystemDefault` | Let D3D11 choose the default hardware device                                           |
| `Name(String)`  | Choose the matching non-software adapter with the most dedicated video memory          |
| `Luid`          | Choose one exact DXGI adapter by LUID                                                  |

Adapter selection no longer probes codecs or encodes vendor-specific scores. `Auto` prefers the non-software adapter with the largest dedicated-memory budget and falls back to the Windows default device when no hardware adapter is enumerated. The chosen device is fixed for the `Nictus` instance lifetime.

### Shared Device Ownership

`Nictus` stores `Arc<Graphics>`. `graphics()` exposes that handle so callers can create codecs or engine resources on the same device. Every session receives a clone of the same Arc.

## Implementation

### Initialization Sequence

```rust
let runtime = nictus_core::Runtime::new()?;
let nictus = runtime.create_nictus_with_adapter_selection(
    nictus_core::graphics::adapter::AdapterSelection::Auto,
)?;
```

`Runtime::create_nictus*` returns `NictusError` for graphics-device failures. The returned `Nictus` retains a private runtime guard, so native services cannot be shut down while a `Nictus` value is still alive. Low-level `SenderSession::new` and `ReceiverSession::new` accept an existing `Arc<Graphics>` for custom embedding.

### Session Construction

`Nictus::create_sender_session` validates the request, chooses an encoder implementation, creates video and optional audio tracks, creates a peer connection, and installs the observer and input data-channel path.

`Nictus::create_desktop_sender` performs the same core construction and additionally:

1. Requires a hardware encoder.
2. Sets `audio_enabled` according to the desktop audio configuration.
3. Attaches WGC, system audio, and optional input after the core session exists.

### Shutdown Sequence

```text
drop DesktopSender / SenderSession values
  -> drop all Nictus instances
  -> drop Runtime
```

The final `Runtime` drop removes logging hooks and calls librtc shutdown. `Runtime` is one-shot; no new peer connection or second runtime is supported after that point.

## Collaborators

- `Graphics` owns the D3D11 device and immediate context.
- `VideoCodecCatalog` probes available encoder implementations on that Graphics device.
- `SenderSession` retains the shared Graphics Arc for the lifetime of its encoder factory.
- `DesktopSender` shares the Graphics device with capture texture slots and conversion.

## Invariants and Failure Handling

- Only one active `Runtime` can exist in a process.
- A failed initialization returns `RuntimeError` and must stop application startup.
- Auto selection never scores encoders; explicit `Name` or `Luid` selection is used when a specific GPU policy is required.
- `new_for_adapter` requires the same adapter as any engine texture that will be shared into Nictus.
- All sessions, tracks, channels, and frames must be dropped before the final runtime owner is released.
- The SDK normally creates one Nictus instance per process; multiple instances are allowed but each owns a separate Graphics value.

## Change Checklist

- `cargo build -p nictus-agent`
- `cargo test -p nictus-core --doc`
- `cargo clippy -p nictus-core --all-targets -- -D warnings`
- Re-run adapter placement and codec discovery checks when changing Graphics or codec support.

## Related Documents

- [SenderSession](sender-session.md)
- [Desktop media session](desktop-session.md)
- [Graphics](../hal/graphics.md)
- [Lifecycle and threading](../../../architecture/lifecycle.md)
