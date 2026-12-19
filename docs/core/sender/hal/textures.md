# Textures and Slots

> `Texture` is the common D3D11 image lease used by sender capture, FFmpeg decoding, encoding, and rendering; producer-specific storage stays private behind an internal trait.

## Read This When

Read this page before changing texture metadata, sender slot ownership, D3D11VA frame retention, GPU-to-CPU download, native frame ownership, or texture release.

## Responsibilities

- Expose one producer-independent `Texture` value.
- Carry the owning `Graphics`, native D3D11 resource, format, geometry, and texture-array slice.
- Let sender slots and decoder frames implement private storage policies.
- Retain a slot or FFmpeg frame until the final texture clone is released.
- Keep conversion and CPU download outside the texture abstraction.

## Source Map

| Item                              | Path                               |
| --------------------------------- | ---------------------------------- |
| Texture facade and storage trait  | `core/src/graphics/texture.rs`     |
| Sender slot pool                  | `core/src/sender/texture_slots.rs` |
| Decoder-owned texture storage     | `core/src/codec/decoder.rs`        |
| Hardware converter and downloader | `core/src/convert/video.rs`        |
| WGC producer                      | `core/src/sender/capture/video.rs` |

## Design

### One Texture Facade

`Texture` wraps an internal `Arc<dyn TextureStorage>`. The storage interface exposes only:

- The owning `Arc<Graphics>`.
- The native `ID3D11Texture2D`.
- A descriptor containing dimensions, format, array index, and array size.

Callers use the same `graphics()`, `as_raw()`, `width()`, `height()`, `format()`, and array-slice accessors for captured and decoded frames. `Texture` is cheaply cloneable; all clones share one storage owner.

The concrete sender and decoder storage types are private. Neither `graphics` nor external callers need to know whether a texture pins a capture slot or an FFmpeg frame.

### Sender Slot Ownership

`sender::texture_slots::TextureSlots` owns only currently free slots. `prepare` pops one slot and wraps it in a private pooled storage value that implements the texture storage trait.

The value is returned as a `Texture`. When the final clone is dropped, the storage value is dropped and returns its slot to the free list. This preserves automatic lifetime-based recycling without an `occupied` flag or an explicit release method.

If the pool itself is gone, returning the slot is unnecessary. The outstanding texture still owns its D3D11 resource until the final clone is dropped.

### Decoder-Owned Storage

FFmpeg D3D11VA output uses the same `Texture` facade. The decoder constructs a private storage value that owns:

- The decoded `ID3D11Texture2D`.
- The shared `Graphics`.
- The decoded geometry and texture-array index.
- The retained `AVFrame`.

The `AVFrame` lease is released only after the final `Texture` clone is dropped. No separate public decoded-texture type is needed.

### Bounded In-Flight Frames

`DEFAULT_VIDEO_SLOT_COUNT` is 8. `TextureSlots::prepare` removes a slot from the free list before conversion. If the list is empty, it returns `Ok(None)` and the caller drops the current source frame instead of waiting or evicting an in-flight frame.

### Conversion Is a Service

Texture values do not own converters. `TextureSlots` keeps the D3D11 video
processor used for capture normalization, while the software encoder uses a
`TextureDownloader` from `convert::video`.

This keeps sender-only conversion and row-padded CPU readback out of decoded textures, rendering, and the common graphics API.

## Implementation

### Slot Creation

`TextureSlots::new` validates non-zero dimensions and slot count. NV12 requires even width and height.

It preallocates single-mip, single-sample, default-usage textures with render-target and shader-resource bind flags, creates one shared converter, and places all slots in the free list.

### Preparing a Capture Frame

1. Remove one slot from the free list.
2. Construct a private pooled texture storage containing that slot.
3. Convert the WGC source texture into the slot.
4. Flush the shared immediate context.
5. Return the resulting `Texture`.

If conversion fails, the partially prepared texture is dropped and its slot returns automatically.

### GPU-to-CPU Download

`TextureDownloader::download_nv12` is used by the software encoder.

- BGRA/RGBA input is scaled and converted to NV12 on the GPU.
- Matching NV12 input is copied directly.
- The source is copied to a staging texture, mapped once, copied into owned bytes while retaining row pitch, and unmapped.

### Native Frame Ownership

WebRTC native sender frames transfer a boxed `Texture` clone through `RTCVideoFrameOwner`. The release callback drops the box, and therefore the texture, exactly once.

Decoded native frames transfer an `Arc<DecodedVideoFrame>` owner. Both paths retain the underlying producer storage until the native consumer releases the frame.

## Collaborators

| Collaborator            | Relationship                                                     |
| ----------------------- | ---------------------------------------------------------------- |
| WGC                     | Produces a transient BGRA frame copied into a pooled sender slot |
| `TextureSlots`          | Implements pooled storage for capture textures                   |
| FFmpeg decoder          | Implements retained `AVFrame` storage for decoded textures       |
| FFmpeg hardware encoder | Retains a `Texture` owner until its D3D11 frame is released      |
| Software encoder        | Downloads a texture through `TextureDownloader`                  |
| `ReceiverRenderer`      | Consumes the common texture facade without slot or frame details |

## Invariants and Failure Handling

- A slot is unavailable while any `Texture` clone still owns its pooled storage.
- No free slot means drop the frame, not wait.
- All textures in one pool use one `Graphics` device.
- A texture belongs to one exact `Graphics` instance, not merely one adapter LUID.
- Invalid dimensions, formats, and slot counts return typed errors.
- NV12 requires even dimensions.
- Decoder storage keeps the `AVFrame` alive until after the native texture reference is released.
- CPU mapping preserves row pitch and copies mapped bytes once before unmapping.
- Do not expose sender slot types or decoder frame types through `Texture` accessors.

## Change Checklist

```powershell
cargo build -p nictus-agent
cargo clippy -p nictus-core --all-targets -- -D warnings
cargo test -p nictus-core --doc
```

Texture lifetime and hardware video behavior require user validation on Windows.

## Related Documents

- [Graphics](graphics.md)
- [Video capture](../capture/video.md)
- [Video conversion](../convert/video.md)
- [Encoder backends](../codec/encoder-backends.md)
- [WebRTC media conversion](../streamer/tracks-media.md)
