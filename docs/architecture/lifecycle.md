# Lifecycle and Threading

> This page centralizes process initialization, shared GPU ownership, capture and session threads, WebRTC resources, and shutdown order.

## Read This When

Read this page before changing thread creation, lock scope, task scheduling, resource `Drop`, reconnect behavior, or `shutdown` semantics.

## Responsibilities

This page defines cross-module lifecycle constraints. Field-level ownership details remain in the owning module pages.

## Source Map

| Topic                        | Path                                                                         |
| ---------------------------- | ---------------------------------------------------------------------------- |
| Process initialization       | `core/sender/src/lib.rs`                                                     |
| WGC thread                   | `core/sender/src/capture/video.rs`                                           |
| Desktop capture worker       | `core/sender/src/desktop.rs`                                                 |
| WebRTC object release        | `core/sender/src/streamer/connection.rs`                                     |
| Agent session thread         | `app/agent/src/session.rs`                                                   |
| Broker connection management | `app/broker/src/transport.rs`                                                |
| Browser shutdown             | `core/receiver/src/media/session.ts`, `core/receiver/src/session/backend.ts` |

## Design

### Process Resources

`nictus_core::initialize()` is process-wide:

1. It keeps one WinRT MTA reference alive for the process lifetime.
2. It checks the librtc ABI version and initializes librtc.
3. It installs FFmpeg and WebRTC log bridges.

`shutdown()` is not reference-counted. The application calls it only after all `Nictus`, sessions, tracks, channels, and frames are gone.

### Instance Resources

`Nictus` owns `Arc<Graphics>`. Multiple sessions share that device. Automatic adapter selection scores hardware encoders once and does not switch GPUs per session.

### Session Resources

- Native `MediaSession` owns the peer connection, media tracks, signaling callback, and input channels.
- `MediaSessionMedia` is a cloneable handle intended for the media producer thread.
- `DesktopMediaSession` additionally owns input and capture workers.
- Browser `MediaSession` owns the backend, media facade, and signaling callbacks.

## Implementation

### Native Thread Topology

| Thread or executor       | Work                                                                                   |
| ------------------------ | -------------------------------------------------------------------------------------- |
| Caller runtime           | `MediaSession` signaling methods and librtc future completion                          |
| `nictus-wgc`             | WinRT apartment, DispatcherQueue, WGC callback, frame limiting, and texture conversion |
| `nictus-capture`         | Owns audio capture and video capture for one desktop session and waits for stop        |
| `nictus-input`           | Drains the bounded input queue and injects HID reports                                 |
| `nictus-cursor`          | Polls cursor visibility every 100 ms and publishes on change or heartbeat              |
| Agent `nictus-session-*` | One current-thread Tokio runtime per session, driving Gateway signaling                |
| librtc-owned threads     | Observer, track sink, and completion callbacks                                         |

`VideoCaptureWorker::start` creates the WGC thread. That thread initializes its apartment, dispatcher queue, capture item, and capture API, then publishes control handles or a startup error through a channel. The caller considers capture started only after that publication.

### Desktop Session Order

`DesktopCaptureController::new` starts the desktop capture worker and blocks until its startup result arrives. The worker opens audio capture first, then screen capture. Both live until the controller receives a stop message.

Desktop sessions use the same encoder selection as source-agnostic sessions. Explicit encoder implementations are retained, including the H.264 x264 fallback. Automatic selection prefers hardware and falls back to x264 only for H.264 when no usable hardware encoder is available; AV1 and HEVC have no software fallback.

### Native Drop Order

`DesktopMediaSession` fields are ordered as:

```text
input
capture controller
media session
```

The explicit `Drop` stops input first. The capture controller then stops and joins its worker, releasing capture devices before the `MediaSession` field releases tracks and the peer connection.

`RTCPeerConnection::drop` detaches stored tracks before closing the native peer. librtc destroys codec bridge factory and encoder objects as part of the peer-connection lifecycle.

### Browser Shutdown Order

`MediaSession::close()` starts backend and media cleanup together:

1. `MediaSessionBackend::close()` removes external state subscriptions, starts closing both signaling stream halves, immediately closes the input channel and peer connection, and stops the adaptive jitter controller.
2. `MediaSessionMedia::close()` removes input and output listeners, stops media-track subscriptions and statistics, closes input capture, and starts closing the renderer.
3. Renderer cleanup cancels the track processor reader, destroys GPU resources, and disposes application frame processors without delaying peer-connection release.

Repeated close calls return the same completion promise. A peer state of `failed` or `closed` starts backend cleanup automatically because this session lifecycle does not negotiate an ICE restart.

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
- `MediaSessionMedia` accepts frames only while the WebRTC state is `Connected`.
- Close paths are idempotent.
- `initialize()` can return `false`; the application must not continue.
- No new librtc object may be created after `shutdown()`.

## Change Checklist

- Recheck all `Drop` order and thread joins when reordering fields.
- Recheck callback thread affinity before introducing blocking work.
- Prefer `parking_lot` for synchronous state; use Tokio synchronization only when a guard crosses `.await`.
- Run `cargo clippy -p nictus-core -p nictus-agent --all-targets -- -D warnings`.
- Run `yarn workspace @nictus/core typecheck` for receiver lifecycle changes.

## Related Documents

- [End-to-end flows](flows.md)
- [Native SDK lifecycle](../core/sender/sdk/instance-and-lifecycle.md)
- [Desktop media session](../core/sender/sdk/desktop-session.md)
- [Browser session backend](../core/receiver/sdk/session-backend.md)
