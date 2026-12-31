# WebRTC Encoder Adapter

> `NictusVideoEncoderFactory` exposes the project's FFmpeg encoder facade through librtc's codec interfaces while preserving frame metadata and forcing the first frame keyframe.

## Read This When

Read this page before changing SDP codec format support, encoder initialization, frame types, PTS/RTP mapping, rate control, or codec lifecycle logging.

## Responsibilities

- Implement `IVideoEncoderFactory` and `IVideoEncoder`.
- Map FFmpeg errors to WebRTC codec status categories.
- Initialize one FFmpeg backend from WebRTC settings.
- Convert WebRTC encoder requests into `VideoFrame` submissions.
- Preserve RTP and capture timestamps for each output packet.
- Copy encoded packet bytes into an owned `Arc`.

## Source Map

| Item                         | Path                                       |
| ---------------------------- | ------------------------------------------ |
| Factory and adapter          | `core/sender/src/session/encoder.rs`       |
| WebRTC codec Rust interfaces | `core/sender/src/rtc/codec/mod.rs`    |
| C ABI method tables          | `core/sender/src/rtc/codec/bridge.rs` |
| FFmpeg facade                | `core/sender/src/codec/encoder.rs`         |

## Design

### Factory Scope

One `NictusVideoEncoderFactory` is created per session with:

- Selected backend implementation.
- Selected codec ID.
- Shared Graphics device.

The factory advertises exactly one SDP format and accepts only that codec. Both empty scalability mode and `L1T1` are considered compatible; other modes are unsupported.

Hardware backends report power efficiency; the software fallback does not.

### Metadata Routing

The WebRTC encoder receives `VideoFrame` values whose timestamps may not be available directly on FFmpeg packets. The adapter stores a `FrameMetadata` entry keyed by derived PTS:

```text
pts = timestamp_us * 90 / 1000
```

When a packet arrives, it removes metadata by `packet.pts()`. If the exact PTS is unavailable, it falls back to the most recent submitted metadata.

## Implementation

### Encoder Information

The adapter reports:

- Implementation name `ffmpeg-<codec-name>`.
- Hardware acceleration and native handle support for NVENC/QSV.
- No trusted rate controller.
- Resolution alignment of 2 pixels.

### Initialization

`init`:

1. Validates codec identity and non-zero dimensions/FPS.
2. Clamps FPS to `1..=255`.
3. Clamps start bitrate into the configured min/max range.
4. Creates the FFmpeg `VideoEncoder`.
5. Clears pending and last metadata.
6. Sets `force_initial_keyframe = true`.

### Frame Submission

Frame type resolution:

- First frame: force `Key`.
- WebRTC requests key: set `Key`.
- Any non-empty type request without key: set `Delta`.
- Empty request: preserve the source frame type.

The adapter extracts RTP and capture timestamps before submitting the frame. If the backend reports pending, it logs the full input queue but still records metadata for the consumed submission.

### Encoded Image

On `next_encoded_image`:

1. Poll the backend packet.
2. Return `None` on `Poll::Pending`.
3. Recover frame metadata.
4. Copy packet bytes into `Arc<[u8]>`.
5. Report key/delta, dimensions, RTP timestamp, and capture timestamp.

### Rate Changes

`set_rates` prefers non-zero `bitrate`; otherwise it uses `target_bitrate`. It clamps the result to the session's min/max range and applies a valid FPS or retains the previous maximum. Backend failure leaves the previous public settings unchanged. Meaningful target changes (at least 10% and 250 kbps) are logged at INFO; smaller estimator adjustments remain DEBUG-only.

## Collaborators

| Collaborator              | Interaction                                            |
| ------------------------- | ------------------------------------------------------ |
| `session`                 | Injects a factory into `RTCVideoCodecFactories`        |
| `rtc::codec::bridge` | Calls the Rust trait through C function tables         |
| FFmpeg encoder            | Produces reusable borrowed packets                     |
| librtc VideoAdapter       | Calls init, encode, next image, set rates, and release |

## Invariants and Failure Handling

- The first backend frame after initialization must request a keyframe.
- Encoded bytes must be copied before the native packet is released.
- PTS-keyed metadata must never change frame content or timestamps.
- Unsupported codec formats fail factory creation or encode.
- Invalid dimensions, frame rate, bitrate, storage kind, and device identity map to invalid-argument or unsupported statuses.
- Resource allocation failures map to resource-exhausted status.
- `release` clears all encoder and metadata state.

## Change Checklist

```powershell
cargo build -p nictus-agent
cargo clippy -p nictus-core --all-targets -- -D warnings
cargo test -p nictus-core --doc
```

ABI or method-table changes also require rebuilding the native librtc bridge and updating both ABI version constants.

## Related Documents

- [Encoder backends](CoreSenderCodecEncoderBackends.md)
- [Codec C bridge](CoreSenderRtcCodecBridge.md)
- [Native MediaSession](CoreSenderSdkMediaSession.md)
