# Textures and Pools

> Media texture leases decouple a WGC frame callback from downstream encoding; a reusable `TexturePool` bounds in-flight frames and drops new work when full instead of increasing latency.

## Read This When

Read this page before changing texture formats, conversion targets, slot counts, GPU-to-CPU mapping, native frame ownership, or texture release.

## Responsibilities

- Represent BGRA, RGBA, and NV12 textures.
- Reserve fixed-size texture slots for capture output.
- Retain the shared Graphics device through a unified texture handle.
- Convert textures to raw D3D11 targets or CPU-readable NV12 buffers.
- Release a slot only when the final texture owner is dropped.

## Source Map

| Item                           | Path                                   |
| ------------------------------ | -------------------------------------- |
| Texture and frame buffer types | `core/sender/src/media/mod.rs`               |
| Texture pool                   | `core/sender/src/media/texture_pool.rs`       |
| D3D11 Video Processor converter| `core/sender/src/convert/video.rs`          |
| WGC producer                   | `core/sender/src/capture/video.rs`     |

## Design

### Shared Texture Resource

`NativeTexture` owns the native resource layer:

- Shared `Arc<Graphics>`.
- Native `ID3D11Texture2D`.
- D3D11 description.

`Graphics` owns the converter directly as a `Mutex<HardwareConverter>`.
Textures reach it through their retained `Arc<Graphics>` rather than storing a
second converter reference. The converter holds only D3D11 COM interfaces, so
there is no `Graphics -> converter -> Graphics` Rust reference cycle.

`Slot` contains only `Arc<NativeTexture>` and an occupied atomic flag. `Texture`
delegates resource operations to `NativeTexture` and holds an optional
`Arc<Slot>` lease. Pool textures carry a lease; decoder-owned textures do not.

### Bounded In-Flight Frames

`DEFAULT_VIDEO_TEXTURE_POOL_CAPACITY` is 8. `TexturePool::prepare` performs an atomic compare-and-exchange on each internal slot before conversion:

```text
false -> true  = reservation succeeds
all slots true = return Ok(None)
```

The caller drops the source frame on `Ok(None)`. It never waits or evicts a live texture.

### Reusable Conversion Target

`TexturePool` preallocates single-mip, single-sample, default-usage textures with
render-target and shader-resource bind flags. For capture it normally creates
NV12 targets at the configured session resolution.

`VideoCapture` owns this pool. Its public constructor accepts output dimensions
and the shared `Graphics`, then creates the pool internally.

## Implementation

### Slot Creation

`TexturePool::new` validates non-zero dimensions and slot count. NV12 requires even width and height.

Each pooled texture retains its `Graphics`. The converter mutex on that
`Graphics` serializes D3D11 Video Processor conversion while allowing the
immediate context itself to be shared across subsystems.

### Preparing a Capture Frame

1. Atomically reserve a slot.
2. Wrap it in a `Texture` lease.
3. Convert the WGC source texture into the slot texture.
4. Flush the shared immediate context.
5. Return `Arc<Texture>`.

### Software Access

`Texture::to_buffer` supports two cases:

- BGRA/RGBA: GPU-convert and scale into a temporary NV12 texture.
- NV12: copy the full hardware allocation to staging and expose the requested
  visible dimensions. Decoder surfaces may be larger because of hardware
  alignment.

It then copies to a staging texture, maps it, copies mapped bytes once, unmaps, and returns `FrameBuffer` with row pitch and dimensions. The bytes may include D3D11 row padding.

`Texture::convert_to_raw` validates the target belongs to the same Graphics device and converts directly into a caller-owned raw texture.

### Native Frame Ownership

For WebRTC native frames, Rust transfers an `Arc<Texture>` owner through the C ABI. Ownership returns through `Arc::from_raw` only at the ABI point that reclaims the owner. C++ discarding a frame calls the owner release callback.

## Collaborators

| Collaborator            | Ownership relationship                               |
| ----------------------- | ---------------------------------------------------- |
| WGC                     | Borrows its own raw frame, then acquires a `Texture` |
| Desktop sink            | Receives `Arc<Texture>` in the captured frame        |
| WebRTC media conversion | Converts texture lease to opaque native owner        |
| FFmpeg hardware frame   | Retains texture through an FFmpeg buffer owner       |
| Software encoder        | Downloads via `to_buffer` into row-padded NV12       |

## Invariants and Failure Handling

- A slot is not considered free until the final texture reference is released.
- A non-pool texture has no slot lease and releases only its native resource.
- No free slot means drop the frame, not wait.
- All textures in one pool use one Graphics device.
- Invalid dimensions, formats, and slot counts return configuration errors.
- NV12 requires even dimensions.
- `texture_format()` treats unknown DXGI formats as a programming error.
- CPU mapping preserves row pitch and copies once before unmapping.
- Do not clone texture Arcs for logging or temporary diagnostics.

## Change Checklist

```powershell
cargo build -p nictus-agent
cargo clippy -p nictus-core --all-targets -- -D warnings
cargo test -p nictus-core --doc
```

Texture lifetime and hardware video behavior require runtime validation by the user.

## Related Documents

- [Graphics](CoreSenderGraphics.md)
- [Video capture](CoreSenderCaptureVideo.md)
- [Encoder backends](CoreSenderCodecEncoderBackends.md)
- [WebRTC media conversion](CoreSenderRtcTracksMedia.md)
