# Native MediaSession

> `MediaSession` is the transport-neutral source of one video stream and optional audio stream; it owns WebRTC signaling and track state while callers supply frames.

## Read This When

Read this page before changing session negotiation, media-track setup, data-channel input, encoder selection, or the source-agnostic frame submission API.

## Responsibilities

`MediaSession` owns:

- Immutable `MediaSessionConfig`.
- One video track and optional audio track.
- WebRTC peer connection and observer.
- SDP offer/answer state and pending ICE candidates.
- An optional `input` data-channel handler.
- Cloneable `MediaPublisher` and `HostCursorPublisher` handles.

It does not own capture. `Nictus::create_media_session` exposes this
source-agnostic form; `Nictus::create_capture_media_session` attaches monitor
or window capture through `session::capture`.

## Source Map

| Item                                | Path                                     |
| ----------------------------------- | ---------------------------------------- |
| Session types and implementation    | `core/sender/src/session/mod.rs`         |
| Encoder factory adapter             | `core/sender/src/session/encoder.rs`     |
| WebRTC media tracks                 | `core/sender/src/rtc/track.rs`      |
| Data channels                       | `core/sender/src/rtc/channel.rs`    |
| Peer construction and configuration | `core/sender/src/rtc/connection.rs` |

## Design

### Configuration and Validation

`MediaSessionConfig` contains:

- An opaque application ID.
- A `VideoStreamConfig` containing codec, resolution, FPS, and the minimum,
  initial target, and maximum bitrates.
- ICE servers.
- Whether to create an outgoing audio track.
- Pacer burst interval.
- WebRTC field trials.
- Explicit or automatic encoder implementation.

Before creating any native objects, core validates non-zero resolution and FPS,
even dimensions, an ordered bitrate range, and encoder/codec compatibility.

The default session field trials differ from `RTCFieldTrials::default()`: sessions use a 250 ms congestion-window queue limit and a 30 kbps minimum congestion-window bitrate, disable queue growth in favor of dropping frames, and enable ALR probing and rapid bandwidth recovery.

ICE candidate pooling is not configurable. Sessions gather candidates only for
the current peer connection after its local description is set.

### Encoder Selection

When `encoder_implementation` is not set:

1. Probe implementations on the shared Graphics.
2. Prefer the first hardware implementation.
3. For H.264 only, use the x264 software fallback if no hardware implementation exists.

AV1 and HEVC sessions fail when no hardware implementation is available.
Capture-backed sessions use the same selection and require the selected encoder
to accept D3D11 texture frames.

### Media Activation

`MediaPublisher` holds `active: Arc<AtomicBool>`. The peer observer sets it true only for `MediaSessionState::Connected`. Frames published in every other state are discarded.

## Implementation

### Creation

`session::create_media_session` performs these steps:

1. Validate the session configuration.
2. Select an encoder.
3. Create `MediaStreamTrack<VideoTrack>`.
4. Create `MediaStreamTrack<AudioTrack>` when audio is enabled.
5. Build the public media and cursor publishers.
6. Create an `RTCConfigurationBuilder` with ICE servers, pool size, pacer interval, and field trials.
7. Create `NictusVideoEncoderFactory` for the selected implementation.
8. Create the peer connection with that factory and `MediaSessionObserver`.
9. Apply the minimum, start, and maximum bitrates from `VideoStreamConfig` with
   `RTCPeerConnection::set_bitrate` before adding tracks. WebRTC treats the start
   rate as its initial estimator prior and encoder rate.
10. Add the audio track, if present.
11. Add the video track with the same minimum and maximum bitrate and the
    configured maximum frame rate.

### Offer and Answer

`MediaSession::start()` creates an offer, applies it as the local description, and emits `Signal::Offer`.

`MediaSession::on_signal` handles the input direction:

- Remote offer: apply it, create an answer, apply the answer locally, and emit `Signal::Answer`.
- Remote answer: apply it.
- ICE candidate: apply immediately if a remote description exists; otherwise buffer it.

The session permits only one remote description. A second offer or answer returns `RemoteDescriptionAlreadySet`.

### Input Data Channel

When the peer observer receives a data channel:

- Channels whose label is not `input` are ignored.
- `SessionInputSink` decodes named-field MessagePack into `InputMessage`.
- The currently installed application handler runs on the WebRTC callback thread and must return immediately.
- The channel handle is retained so `HostCursorPublisher` can publish host cursor state.

### Frame Publishing

`MediaPublisher::publish_video` checks `is_active()` and then calls the local
video track. `publish_audio` additionally requires an audio track.

The cloneable handle lets capture threads publish without borrowing the owning
`MediaSession`.

## Collaborators

| Collaborator          | Interaction                                                                      |
| --------------------- | -------------------------------------------------------------------------------- |
| `session::capture`    | Builds config, creates the session, attaches capture/input                       |
| `adapter`             | Implements the WebRTC encoder factory                                            |
| `rtc`            | Provides tracks, peer connection, descriptions, channels, and observer callbacks |
| `input`               | Receives decoded remote input and cursor-state publication                       |
| Application signaling | Implements `MediaSessionSignaling` to deliver and receive signals                |

## Invariants and Failure Handling

- An offer or answer description must not contain empty SDP.
- ICE candidates can arrive before the remote description and are drained after it is applied.
- Invalid or closed input messages are logged and rejected without blocking the channel.
- The input callback must not perform network or long-running work.
- Frame publication does not block on connection establishment; it returns `false` when inactive.
- The `MediaSession` must outlive the final encoded frame/texture owner chain.
- Dropping a session sets media inactive, but all WebRTC objects must be gone before process shutdown.

## Change Checklist

```powershell
cargo test -p nictus-core --doc
cargo clippy -p nictus-core --all-targets -- -D warnings
```

When changing `core/sender/cxx/rtc.h`, update both ABI version constants and rebuild the native librtc bridge.

## Related Documents

- [Capture media session](CoreSenderSdkCaptureSession.md)
- [WebRTC encoder adapter](CoreSenderCodecWebrtcAdapter.md)
- [Peer connections and signaling](CoreSenderRtcAbiPeer.md)
- [Track and channel ownership](CoreSenderRtcTracksMedia.md)
