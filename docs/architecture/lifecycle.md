# Lifecycle and Threading

> This page centralizes process initialization, shared GPU ownership, capture and session threads, WebRTC resources, and shutdown order.

## Read This When

Read this page before changing thread creation, lock scope, task scheduling, resource `Drop`, reconnect behavior, or `shutdown` semantics.

## Responsibilities

This page defines cross-module lifecycle constraints. Field-level ownership details remain in the owning module pages.

## Source Map

| Topic                        | Path                                                                         |
| ---------------------------- | ---------------------------------------------------------------------------- |
| Process initialization       | `core/src/lib.rs`                                                     |
| WGC thread                   | `core/src/sender/capture/video.rs`                                           |
| Desktop capture worker       | `core/src/sender/desktop.rs`                                                 |
| WebRTC object release        | `core/src/rtc/connection.rs`                                     |
| Agent session thread         | `app/agent/src/session.rs`                                                   |
| Broker connection management | `apps/broker/src/transport.rs`                                               |
| Browser shutdown             | `core/receiver/src/media/session.ts`, `core/receiver/src/session/backend.ts` |

## Design

### Process Resources

`nictus_core::Runtime::new()` is process-wide and one-shot:

1. It checks the librtc ABI version and initializes librtc.
2. It installs FFmpeg and WebRTC log bridges.

`Runtime` is explicitly owned rather than a pair of free functions. Creating it initializes the native services; dropping its final owner shuts them down. `Nictus` retains a private runtime guard, so dropping a `Runtime` variable while a `Nictus` value still exists defers shutdown until that `Nictus` is dropped. The application must still drop all sessions, tracks, channels, and frames before the last `Nictus`/runtime owner is released.

`Runtime::new()` does not initialize WinRT or COM on the calling thread. Each WGC capture worker owns and releases its multithreaded apartment, which keeps UI hosts such as winit free to use an STA.

### Instance Resources

`Nictus` owns `Arc<Graphics>`. Multiple sessions share that device. Automatic adapter selection chooses the hardware adapter with the most dedicated video memory once and does not switch GPUs per session.

### Session Resources

- Native `SenderSession` owns the peer connection, media tracks, signaling callback, and input channels.
- `SenderMediaHandle` is a cloneable handle intended for the media producer thread.
- `DesktopSender` additionally owns input and capture workers.
- Browser `MediaSession` owns the backend, media facade, and signaling callbacks.

## Implementation

### Native Thread Topology

| Thread or executor       | Work                                                                                   |
| ------------------------ | -------------------------------------------------------------------------------------- |
| Caller runtime           | `SenderSession` signaling methods and librtc future completion                          |
| `nictus-wgc`             | WinRT apartment, DispatcherQueue, WGC callback, frame limiting, and texture conversion |
| `nictus-capture`         | Owns audio capture and video capture for one desktop session and waits for stop        |
| `nictus-input`           | Drains the bounded input queue and injects HID reports                                 |
| `nictus-cursor`          | Polls cursor visibility every 100 ms and publishes on change or heartbeat              |
| Agent `nictus-session-*` | One current-thread Tokio runtime per session, driving Gateway signaling                |
| librtc-owned threads     | Observer, track sink, and completion callbacks                                         |

`VideoCaptureWorker::start` creates the WGC thread. That thread initializes its apartment, dispatcher queue, capture item, and capture API, then publishes control handles or a startup error through a channel. The caller considers capture started only after that publication.

### Desktop Session Order

`DesktopCaptureController::new` starts the desktop capture worker and blocks until its startup result arrives. The worker opens audio capture first, then screen capture. Both live until the controller receives a stop message.

Capture-backed video requires a hardware encoder. `select_hardware_encoder` rejects the software fallback before creating the desktop media session.

### Native Drop Order

`DesktopSender` fields are ordered as:

```text
input
capture controller
media session
```

The explicit `Drop` stops input first. The capture controller then stops and joins its worker, releasing capture devices before the `SenderSession` field releases tracks and the peer connection.

`RTCPeerConnection::drop` detaches stored tracks before closing the native peer. librtc destroys codec bridge factory and encoder objects as part of the peer-connection lifecycle.

### Browser Shutdown Order

`MediaSession::close()` closes `MediaSessionMedia` first:

1. Remove input and output event listeners.
2. Stop media-track subscriptions.
3. Stop the statistics timer.
4. Close input capture.
5. Close the renderer, cancel the track processor reader, destroy GPU resources, and dispose the application frame processor.

`MediaSessionBackend::close()` then removes external state subscriptions, closes both signaling stream halves, closes the peer, and stops the adaptive jitter controller.

## Collaborators

- Capture callbacks must not wait for networking or input.
- UI frame presentation must not become the only source of authoritative media state.
- `VideoAdapter` decides whether a captured frame is actually sent; capture keeps its configured output rate.
- Input is bounded and lower priority than media.
- Statistics and jitter sampling are asynchronous and must not block frame delivery.

## Invariants and Failure Handling

- A WGC texture is valid only during its callback.
- `Texture` holds a slot reservation until the last `Arc` is released.
- A panicking frame sink is caught and converted to a capture-handler error.
- `SenderMediaHandle` accepts frames only while the WebRTC state is `Connected`.
- Close paths are idempotent.
- `Runtime::new()` can fail with a librtc initialization error; the application must not continue.
- Only one active `Runtime` is allowed. A second creation returns `RuntimeError::AlreadyActive`.
- Once the runtime has shut down, creating another returns `RuntimeError::Closed`; librtc is not reinitialized.

## Change Checklist

- Recheck all `Drop` order and thread joins when reordering fields.
- Recheck callback thread affinity before introducing blocking work.
- Prefer `parking_lot` for synchronous state; use Tokio synchronization only when a guard crosses `.await`.
- Run `cargo clippy -p nictus-core -p nictus-agent --all-targets -- -D warnings`.
- Run `yarn workspace @nictus/core typecheck` for receiver lifecycle changes.

## Related Documents

- [End-to-end flows](flows.md)
- [Native SDK lifecycle](../core/sdk/instance-and-lifecycle.md)
- [Desktop media session](../core/sdk/desktop-session.md)
- [Browser session backend](../core/receiver/sdk/session-backend.md)
