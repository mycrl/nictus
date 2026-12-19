# Tracks, Data Channels, and Media

> Media tracks and data channels use opaque native handles plus Rust-side ownership records; native video textures cross WebRTC as explicitly owned payloads and return through one documented reclamation path.

## Read This When

Read this page before changing track registration, frame sinks, data-channel delivery, native texture ownership, or C frame conversion.

## Responsibilities

- Create typed audio and video tracks.
- Add/remove tracks on a peer connection.
- Register one or more Rust frame sinks.
- Create and receive data channels.
- Broadcast messages to local channel sinks.
- Convert codec frames to and from the WebRTC C frame structures.

## Source Map

| Item                   | Path                                  |
| ---------------------- | ------------------------------------- |
| Tracks and sinks       | `core/src/rtc/track.rs`   |
| Data channels          | `core/src/rtc/channel.rs` |
| Media frame conversion | `core/src/rtc/media.rs`   |
| Session integration    | `core/src/session.rs`          |

## Design

### Typed Tracks

`MediaStreamTrack<T>` is parameterized by the sealed `VideoTrack` or `AudioTrack` type. The wrapper owns an `Arc` around the raw native track and releases it when the final clone is dropped.

Tracks are `Send + Sync`, but their native callback rules still apply.

### Multiple Sinks

Each track registration creates an independent native sink. The Rust wrapper allocates a boxed sink context and transfers it to the registration. On callback:

1. The raw frame is converted into an owned `VideoFrame` or `AudioFrame`.
2. The sink executes inside `catch_unwind`.
3. The raw frame is freed.

The registration listener unregisters the sink when dropped.

### Data-Channel Dispatch

Native data-channel callbacks receive a numeric context id, not a Rust pointer. A global registry maps that id to the channel's current sink map. Late callbacks after channel teardown can therefore find no context and return harmlessly.

### Native Video Ownership

For a sender D3D11 frame, `video_frame_to_raw` transfers a boxed `Texture` clone through `RTCVideoFrameOwner`. For a D3D11VA decoded frame, `decoded_frame_to_raw` transfers an `Arc<DecodedVideoFrame>` owner with a distinct decoded-texture kind; the FFmpeg frame lease therefore stays alive until the final Rust consumer releases it.

When a Rust frame sink receives a native frame, `video_frame_from_raw` or `decoded_frame_from_raw`:

1. Validates the native frame kind and dimensions.
2. Clears the C owner fields.
3. Reconstructs the matching boxed `Texture` or `Arc<DecodedVideoFrame>` owner.

Use `Box::from_raw` or `Arc::from_raw` only at a boundary that actually transfers ownership back to Rust.

## Implementation

### Adding a Track

`RTCPeerConnection::add_track`:

1. Captures the raw track pointer.
2. Creates a completion context that also retains the Rust track.
3. Calls `rtc_add_media_stream_track`.
4. Waits for the callback.
5. Stores the track owner in the connection after success.

If the track has initial video sender parameters, `add_video_track` applies them after attachment. Rejection removes the track before returning an error.

### Sending Media

- `MediaStreamTrack<VideoTrack>::add_frame` validates and converts the frame, calls `rtc_add_video_track_frame`, and disarms the temporary owner only when accepted.
- `MediaStreamTrack<AudioTrack>::add_frame` creates a borrowed `IAudioFrame` view and sends it synchronously. The samples are borrowed only for the call.

### Data Channels

`RTCPeerConnection::create_data_channel` converts options and waits for the native creation callback. `RTCDataChannel` stores:

- Raw native handle.
- Label.
- Sink map.
- Callback registry id.

`send` forwards a borrowed byte slice to librtc. Empty messages are ignored. `register_sink` adds one sink to the local broadcast set; dropping its listener removes and closes it.

## Collaborators

| Collaborator   | Interaction                                                     |
| -------------- | --------------------------------------------------------------- |
| `codec`        | Supplies source and encoded frame types                         |
| HAL texture    | Provides the opaque owner transferred through native frames     |
| WebRTC adapter | Decodes native frames into Rust codec frames                    |
| `session`      | Installs `input` channel sink and retains cursor-state channels |
| FFmpeg encoder | Retains a texture lease until the encoded frame completes       |

## Invariants and Failure Handling

- A native frame callback owns the raw frame and must free it exactly once.
- A sender texture or decoded-frame owner moves from Rust to C++ and back to Rust along the matching media path.
- Do not manually `AddRef()` a `RefCountedObject` immediately before constructing `scoped_refptr`, because the constructor already retains it.
- A discarded native frame must invoke its owner release callback.
- Sink panics are contained and logged.
- All sinks on one channel receive every message.
- Repeated or invalid data-channel sends do not block media.
- Do not drop a sink registration from its own callback.

## Change Checklist

```powershell
cargo build -p nictus-agent
cargo clippy -p nictus-core --all-targets -- -D warnings
cargo test -p nictus-core --doc
```

Texture ownership changes require hardware video validation by the user and native bridge rebuilds when the ABI changes.

## Related Documents

- [ABI, peer, and signaling](abi-peer.md)
- [Codec C bridge](codec-bridge.md)
- [Textures and slots](../hal/textures.md)
