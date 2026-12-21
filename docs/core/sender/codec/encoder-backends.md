# Encoder Backends

> The encoder facade validates one stream configuration, dispatches to NVENC, QSV, or software FFmpeg, and keeps D3D11 texture ownership alive until FFmpeg releases each hardware frame.

## Read This When

Read this page before changing FFmpeg options, hardware device setup, rate control, frame submission, packet draining, or D3D11 buffer ownership.

## Responsibilities

- Validate encoder dimensions, FPS, and bitrate range.
- Select and construct one concrete FFmpeg backend.
- Configure low-delay codec options.
- Submit hardware or software frames.
- Poll encoded packets and apply runtime rate control.
- Flush delayed packets on teardown.

## Source Map

| Item                       | Path                                              |
| -------------------------- | ------------------------------------------------- |
| Facade and ownership types | `core/sender/src/codec/encoder.rs`                |
| NVENC backend              | `core/sender/src/codec/encoder/NVIDIAEncoder.rs`  |
| QSV backend                | `core/sender/src/codec/encoder/QuickSyncVideo.rs` |
| Software backend           | `core/sender/src/codec/encoder/Fallback.rs`       |
| Graphics texture           | `core/sender/src/graphics/mod.rs`                 |

## Design

### One Encoder object per Stream

`VideoEncoder` is `Send` but not `Sync`. It owns the FFmpeg codec context and one reusable packet. Frame submission, packet polling, rate updates, and flush require exclusive access.

The facade dispatches through `MultipleEncoder`:

```text
Fallback -> libx264 / libx265 / libsvtav1
Nvidia   -> h264_nvenc / hevc_nvenc / av1_nvenc
Qsv      -> h264_qsv / hevc_qsv / av1_qsv
```

### Low-Latency Options

Backend options disable lookahead and request low-delay/zero-latency behavior. NVENC uses the low-latency preset, CBR, no lookahead, and forced IDR for requested keyframes. All NVENC codecs enable intra refresh so the GOP-sized `gop_size` becomes a rolling refresh period instead of a periodic full IDR, while strict GOP rate control reduces bitrate fluctuations across that period. QSV uses shallow async depth, no lookahead, and low-delay rate control where applicable. H.264 and HEVC QSV use an unlimited GOP with horizontal intra refresh over a two-second cycle; AV1 QSV does not expose periodic intra refresh. The software x264/x265 path uses ultrafast, zerolatency, and intra refresh where supported. The software AV1 path uses SVT-AV1's fastest real-time preset, low-delay prediction, and CBR without periodic intra refresh.

### Hardware Frame Ownership

Hardware backends wrap an NV12 texture in an FFmpeg D3D11 frame. The buffer payload begins with fields that exactly match `AVD3D11FrameDescriptor`:

```c
ID3D11Texture2D *texture;
intptr_t index;
```

The Rust descriptor appends an `Arc<Texture>` owner. FFmpeg reads only the leading layout. Its buffer free callback drops the descriptor, releasing the texture lease after FFmpeg's final frame reference is gone.

## Implementation

### Construction

The facade validates:

- Non-zero even dimensions representable as `i32`.
- Non-zero FPS.
- Non-zero bitrate values satisfying `min <= bitrate <= max`.

It resolves the FFmpeg codec by name and constructs the selected backend. Unsupported hardware returns an error; it does not switch families.

### Frame Submission

All backends require frame dimensions to match the encoder configuration.

- NVENC and QSV accept only NV12 D3D11 frames on the same Graphics device.
- Fallback accepts software I420.
- Fallback may download a supported D3D11 texture to row-padded NV12 and convert it to I420.

`encode` returns:

- `Poll::Ready(())`: FFmpeg accepted the frame.
- `Poll::Pending`: the frame was consumed but input must be drained before another submission.

Callers must poll output promptly.

### Packet Polling

Each backend reads an encoded packet without allocating a new `AVPacket`. `PacketRef` exposes bytes, keyframe status, and PTS, then unrefs the native packet when dropped.

### Rate Control

Hardware backends update the existing codec context's target bitrate, maximum bitrate, frame rate, and RC buffer size in place. NVENC sizes its VBV window to 100 ms of the current target bitrate on initialization and rate updates, leaving headroom for the IDR that FFmpeg may force while reconfiguring the encoder. The public options are updated only after the backend accepts the values.

FFmpeg's `libsvtav1` wrapper has no runtime rate-control callback and reads `AVCodecContext.bit_rate` only while opening the encoder. Writing those fields after `avcodec_open2` therefore leaves SVT-AV1 encoding at its initial WebRTC start bitrate. The software backend records the latest target and, on the next frame submission, reinitializes only the SVT-AV1 codec context when the target bitrate or FPS changes by at least 10%. Reinitialization is limited to once per second so bandwidth-estimator noise cannot create a stream of keyframes. Other software backends keep the in-place context update path.

Frame dropping remains a caller/WebRTC concern; setting FPS here only changes FFmpeg rate-control input.

## Collaborators

| Collaborator        | Interaction                                                   |
| ------------------- | ------------------------------------------------------------- |
| `RuntimeCodecProbe` | Opens backends to test real availability                      |
| Conversion          | Creates NV12 targets or software I420 frames                  |
| WebRTC adapter      | Converts packets and applies network-driven rate changes      |
| `Graphics`          | Supplies retained device/context handles to hardware backends |

## Invariants and Failure Handling

- The descriptor's leading layout must remain ABI-compatible with FFmpeg.
- The texture owner stays alive until the FFmpeg buffer free callback.
- QSV derives its device and frames from the shared D3D11 context.
- Hardware backends reject software frames and wrong-device textures.
- The first encoded frame should be key; WebRTC adaptation enforces this at a higher layer.
- Negative FFmpeg `AVERROR(EAGAIN)` handling must not be confused with positive `EAGAIN`.
- `flush` occurs only when no frame is concurrently submitted.

## Change Checklist

```powershell
cargo build -p nictus-agent
cargo clippy -p nictus-core --all-targets -- -D warnings
cargo test -p nictus-core --doc
```

GPU codec validation, bitstream compatibility, and FFmpeg behavior require user testing.

## Related Documents

- [Frames and probing](frames-probing.md)
- [WebRTC encoder adapter](webrtc-adapter.md)
- [Textures and slots](../graphics/textures.md)
