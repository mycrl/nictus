# Frames and Codec Probing

> Codec frames carry owned D3D11 texture leases or software I420 planes, and runtime probing validates usable encoder implementations against the shared Graphics device.

## Read This When

Read this page before changing media frame storage, timing fields, codec identifiers, probe behavior, or encoded packet ownership.

## Responsibilities

- Define video and audio frame types accepted by the encoder stack.
- Define codec IDs and backend families.
- Probe encoder implementations on one Graphics device.
- Expose borrowed encoded packets with clear lifetime rules.

## Source Map

| Item                  | Path                               |
| --------------------- | ---------------------------------- |
| Frame and codec types | `core/sender/src/codec/mod.rs`     |
| Encoder facade        | `core/sender/src/codec/encoder.rs` |
| Runtime probe cache   | `core/sender/src/codec/mod.rs`     |
| Codec catalog         | `core/sender/src/adapter.rs`       |

## Design

### Codec Identity and Backend Identity

`VideoCodecId` identifies the bitstream: AV1, AVC/H.264, or HEVC/H.265.

`VideoCodec` identifies an implementation family:

- `Nvidia(VideoCodecId)`
- `Qsv(VideoCodecId)`
- `Fallback` — always H.264 through FFmpeg's `libx264`

This separation allows the session to choose H.264, HEVC, or AV1 while testing
NVENC and QSV independently. Only H.264 has a software fallback.

### Video Frame Payloads

| Payload        | Storage                                | Intended backend  |
| -------------- | -------------------------------------- | ----------------- |
| `D3D11Texture` | `Arc<Texture>` plus array index        | NVENC or QSV      |
| `Software`     | Three independent I420 plane buffers and strides | Software fallback |

The software fallback may also accept a D3D11 frame and download it through the graphics device, but hardware backends reject software frames.

### Timing

`VideoFrame` stores:

- Presentation timestamp in absolute Unix microseconds.
- RTP timestamp on the 90 kHz video clock.
- Requested key or delta type.
- Width and height.

The encoder adapter derives FFmpeg PTS from `timestamp_us * 90 / 1000`.

## Implementation

### Frame Construction

`VideoFrame::d3d11` and `VideoFrame::i420` create payloads without transferring away the caller's shared storage. Submitting a frame passes the `VideoFrame` by value.

`AudioFrame` stores frame count, channels, sample rate, millisecond timestamp, and interleaved `i16` samples.

### Runtime Probe

`RuntimeCodecProbe::probe` checks a cache keyed by:

- Encoder/decoder direction.
- Graphics Arc identity.

The cache stores only a weak Graphics reference and verifies Arc identity before reuse. This prevents stale results after an address is recycled.

On cache miss, the probe tries implementations in preference order:

```text
NVIDIA -> QSV -> x264 fallback (AVC only)
```

Each candidate opens a complete encoder context with a small 1280x720, 30 FPS, 2 Mbps configuration. Registration in FFmpeg alone is insufficient.

### Packet Ownership

`VideoEncoder::next_packet()` returns `Poll::Ready(PacketRef)` or `Poll::Pending`.

`PacketRef`:

- Borrows the encoder's reusable `AVPacket`.
- Exposes encoded bytes and keyframe/PTS metadata.
- Unrefs the packet when dropped.

The WebRTC adapter copies bytes into an `Arc` before returning them across the codec interface.

## Collaborators

| Collaborator     | Interaction                                         |
| ---------------- | --------------------------------------------------- |
| `graphics::Texture` | Supplies hardware frame storage and device identity |
| Encoder backends | Consume one payload family and produce packets      |
| WebRTC adapter   | Converts frame metadata and copies packet output    |
| Session config   | Chooses an implementation from catalog results      |

## Invariants and Failure Handling

- Hardware codec probing is scoped to one concrete Graphics device.
- Probes cache by direction and device identity, not by codec name alone.
- Unknown texture formats are unsupported, not silently converted by codec code.
- Encoded bytes are borrowed only for the `PacketRef` lifetime.
- The frame and texture dimensions must match the initialized encoder.
- A frame is consumed by `encode` even when FFmpeg returns `Poll::Pending`.
- Hardware and software frame storage kinds cannot be mixed accidentally.

## Change Checklist

```powershell
cargo build -p nictus-agent
cargo clippy -p nictus-core --all-targets -- -D warnings
cargo test -p nictus-core --doc
```

Codec availability must be validated on the target GPU and FFmpeg build by the user.

## Related Documents

- [Encoder backends](encoder-backends.md)
- [WebRTC encoder adapter](webrtc-adapter.md)
- [Textures](../graphics/textures.md)
