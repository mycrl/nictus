# Streamer ABI, Peer, and Signaling

> `streamer` wraps the librtc C ABI in Rust, provides runtime-independent signaling futures, and keeps native peer/track ownership behind typed wrappers.

## Read This When

Read this page before changing the librtc ABI version, native peer configuration, observer behavior, SDP/ICE operations, logging, or process shutdown.

## Responsibilities

- Check the loaded librtc ABI version.
- Initialize and shut down librtc.
- Create and configure `RTCPeerConnection`.
- Convert native completion callbacks into `Future`s.
- Expose connection, ICE, track, and data-channel observer events.
- Close native peers and release attached tracks in the required order.

## Source Map

| Item                             | Path                                      |
| -------------------------------- | ----------------------------------------- |
| Public module and ABI version    | `core/sender/src/streamer/mod.rs`         |
| Peer configuration and lifecycle | `core/sender/src/streamer/connection.rs`  |
| SDP and ICE wrappers             | `core/sender/src/streamer/description.rs` |
| Observer bridge                  | `core/sender/src/streamer/observer.rs`    |
| Logging bridge                   | `core/sender/src/streamer/logger.rs`      |
| C ABI declarations               | `core/sender/cxx/streamer/rtc.h`          |

## Design

### ABI Version

The Rust constant and C header currently declare ABI version 20. `streamer::initialize()` calls `rtc_get_abi_version()` before using other librtc functions. A mismatch returns both expected and actual versions.

Any layout or semantic change to `core/sender/cxx/streamer/rtc.h` must update both ABI constants and rebuild the native bridge.

### Runtime-Independent Futures

Native operations such as create offer, create answer, set description, add ICE candidate, add track, and create data channel deliver results through C callbacks. Rust allocates a completion context containing a `futures::channel::oneshot::Sender<bool>` and wakes the waiting task when the native callback runs.

No specific async runtime is required by the streamer module.

### Callback Borrowing

SDP text, ICE text, data-channel bytes, and frame data delivered to native callbacks are borrowed only for that callback. Rust copies any value that must outlive the callback.

## Implementation

### Initialization

`initialize()` performs:

1. ABI version check.
2. WebRTC log-handler installation.
3. `rtc_initialize()`.

Creating a peer can initialize librtc SSL lazily, but that path does not perform the explicit ABI check or install the log bridge. The SDK-level `nictus_core::initialize()` calls the stricter path.

### Peer Configuration

`RTCConfigurationBuilder` supports ICE servers, ICE candidate pool size, pacer burst interval, BUNDLE policy, ICE transport policy, RTCP mux policy, peer identity, and structured field trials.

`RTCFieldTrials` remains structured in Rust and is formatted into WebRTC's `Name/Value/` syntax only at the C boundary.

ICE server strings and field-trial strings are converted to `CString` and copied into librtc while the peer is created.

### Signaling

`create_offer`, `create_answer`, `set_local_description`, `set_remote_description`, and `add_ice_candidate` are `async` wrappers over completion callbacks. Descriptions are consumed by set-description methods; callers clone SDP when they still need to send it.

### Observer Events

`RTCPeerConnectionObserver` receives:

- Signaling state changes.
- Aggregate connection state changes.
- ICE gathering and connection state changes.
- Local ICE candidates.
- Renegotiation-needed events.
- Remote audio/video tracks.
- Remote data channels.

Callbacks run on WebRTC-owned threads. They must not block or call back synchronously into the peer connection.

### Logging

The Rust log bridge converts librtc severity into the `tracing` target `rtc`. Verbose lines become debug; info, warning, and error preserve their levels.

### Shutdown

`RTCPeerConnection::drop` detaches each Rust-retained track, then calls `rtc_close_peer_connection`. Process `shutdown()` runs only after all peer connections, tracks, channels, and frames are destroyed.

## Collaborators

| Collaborator | Interaction                                             |
| ------------ | ------------------------------------------------------- |
| `session`    | Uses peer operations and observer callbacks             |
| `track`      | Adds/removes tracks and registers frame sinks           |
| `channel`    | Creates data channels and receives remote channels      |
| `codec`      | Supplies encoder/decoder factories during peer creation |
| `logger`     | Routes WebRTC logs into `tracing`                       |

## Invariants and Failure Handling

- A completion sender fires exactly once.
- A dropped completion channel becomes `CallbackDropped`.
- Observer callbacks must not block the WebRTC thread.
- Local ICE candidates must be forwarded, including end-of-candidates strings.
- `RTCPeerConnection` is `Send + Sync`, but callbacks still have strict non-blocking rules.
- Shutdown order is peer/track/channel/frame destruction before process shutdown.
- ABI mismatch prevents further native initialization.

## Change Checklist

```powershell
cargo build -p nictus-agent
cargo clippy -p nictus-core --all-targets -- -D warnings
cargo test -p nictus-core --doc
```

If `rtc.h` changes, update both ABI versions, rebuild librtc, and rebuild `gateway/dist` when the public bridge changes.

## Related Documents

- [Tracks, channels, and media](tracks-media.md)
- [Codec C bridge](codec-bridge.md)
- [Lifecycle and threading](../../../architecture/lifecycle.md)
