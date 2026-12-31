# Decoder Backend

> The codec decoder facade opens FFmpeg hardware decoders on the shared D3D11
> device and returns `VideoFrame` values whose payloads are D3D11 texture leases.

## Read This When

Read this page before changing FFmpeg decoder setup, D3D11 device sharing,
texture wrapping, packet timestamps, or hardware decoder selection.

## Responsibilities

- Select the native FFmpeg decoder that exposes D3D11VA support.
- Reuse the caller's shared `Graphics` device through an FFmpeg hardware-device context.
- Wrap returned decoder surfaces in `media::Texture` without copying pixels.
- Preserve packet timestamps and key-frame metadata.
- Retain decoded surfaces until downstream `Arc<Texture>` owners are dropped.

## Source Map

| Item             | Path                                             |
| ---------------- | ------------------------------------------------ |
| Decoder facade   | `core/sender/src/codec/decoder.rs`               |
| Texture wrapper  | `core/sender/src/media/mod.rs`                   |
| Graphics handles | `core/sender/src/graphics/mod.rs`                |

## Design

`VideoDecoderOptions::decoder` directly supplies the public
`VideoDecoderName` (`av1`, `hevc`, or `h264`). `VideoCodecId::decoder_name`
provides the corresponding native FFmpeg decoder name. The facade opens that
name directly and selects `AV_PIX_FMT_D3D11` from FFmpeg's `get_format`
candidates. Naming the native decoder avoids accidentally opening a
software-only decoder such as `libdav1d`.

The decoder receives the caller's `Arc<Graphics>` and transfers retained D3D11
device and immediate-context handles into an `AVD3D11VADeviceContext`. FFmpeg
allocates its own D3D11VA surface pool on that device. The pool uses aligned
surface dimensions, which may be larger than the visible frame.

Each decoded `AVFrame` contains an `ID3D11Texture2D` pointer and array index.
The facade retains a COM reference, wraps it as `media::Texture`, and returns a
`VideoFrame` with a `D3D11Texture` payload. The texture remains valid after the
FFmpeg frame is unrefed because the wrapper owns its own reference.

Optional out-of-band extradata is copied into the FFmpeg codec context.
In-band stream headers remain supported.

## Implementation

### Packet Submission

`decode(&VideoPacket)` copies the owned packet into the decoder's reusable
`AVPacket`, preserving its 90 kHz PTS and key-frame flag. It then submits the
packet and drains every currently available decoded frame. `flush()` sends an
empty packet and drains delayed frames.

`EAGAIN` means the packet must wait until queued frames are received. The facade
retries without unrefing the pending packet.

### Texture Download

Decoder output is NV12 D3D11 memory. `Texture::to_buffer` accepts an NV12
surface whose allocation dimensions are at least the requested visible
geometry. It copies the full aligned surface to a staging texture and returns a
`FrameBuffer` whose requested width and height describe the visible luma region
while retaining the hardware row pitch.

## Collaborators

| Collaborator           | Interaction                                              |
| ---------------------- | -------------------------------------------------------- |
| `Graphics`             | Supplies the shared D3D11 device and immediate context   |
| `media::Texture`       | Wraps returned decoder textures and retains a COM owner  |
| `VideoEncoder`         | Accepts decoded textures directly as NVENC/QSV input     |
| Callers                | Supply packet bytes, 90 kHz PTS, and key-frame metadata  |

## Invariants and Failure Handling

- Hardware frames and the decoder must use the same `Graphics` device.
- The native decoder name must be selected; generic lookup may pick software dav1d.
- Decoder allocations may have aligned dimensions larger than the visible frame.
- A decoded texture owns a retained COM reference independently of the FFmpeg frame.
- EOF from an encoder's post-flush receive loop is treated as no more packets.
- No pixel transfer is required between D3D11VA output and hardware encoding.

## Change Checklist

```powershell
cargo build -p nictus-agent
cargo clippy -p nictus-core --all-targets -- -D warnings
cargo test -p nictus-core --doc
```

GPU codec validation requires an NVIDIA adapter and an FFmpeg build with AV1 NVENC and D3D11VA support.

## Related Documents

- [Frames and probing](CoreSenderCodecFramesProbing.md)
- [Encoder backends](CoreSenderCodecEncoderBackends.md)
- [Textures and pools](CoreSenderMediaTextures.md)
