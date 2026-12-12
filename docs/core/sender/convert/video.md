# Video Conversion

> Video conversion has one GPU-only path for RGB capture into NV12 encoding surfaces and one CPU path for row-padded NV12 into FFmpeg I420 frames.

## Read This When

Read this page before changing color format, color range, chroma location, scaling, software fallback, or D3D11 texture requirements.

## Responsibilities

- Convert and scale BGRA/RGBA D3D11 textures through libplacebo.
- Produce NV12 textures directly in reusable HAL slots.
- Convert row-padded NV12 into FFmpeg-owned I420 planes for software encoding.
- Reject formats or resources the native converter cannot process safely.

## Source Map

| Item                                | Path                                        |
| ----------------------------------- | ------------------------------------------- |
| Rust hardware and software wrappers | `core/sender/src/convert/video.rs`          |
| libplacebo C++ bridge               | `core/sender/cxx/convert/convert.cpp`       |
| C ABI declarations                  | `core/sender/cxx/convert/convert.h`         |
| Texture slots                       | `core/sender/src/hal/texture_slots.rs`      |
| Software encoder                    | `core/sender/src/codec/encoder/Fallback.rs` |

## Design

### Hardware Path

`HardwareConverter` wraps a native `plx_converter`. The C++ bridge owns:

- A libplacebo log.
- A D3D11 GPU wrapper created from the caller's device.
- A reusable renderer with cached shaders and resources.

libplacebo takes its own reference to the D3D11 device. The bridge disables software and forced-software backends, so conversion failures cannot silently move video processing to WARP.

Each call wraps the source and target only for that call; the underlying D3D11 resources remain caller-owned.

### Color Interpretation

RGB capture input is described as:

```text
RGB, full range, sRGB, 4 components
```

NV12 output is described as:

```text
BT.709, limited range, 4:2:0, chroma location left
```

DXGI's interleaved U/V chroma is mapped to libplacebo's encoded `Y, Cr, Cb` component order.

### CPU Path

`SoftwareConverter` uses FFmpeg `sws_getContext` once for one fixed size and repeatedly converts NV12 to `AV_PIX_FMT_YUV420P` with bilinear scaling. It reuses the context but allocates a new destination `AVFrame` buffer for each conversion.

## Implementation

### Hardware Conversion

Rust `HardwareConverter::convert` forwards source and target raw handles to `plx_convert`.

The C++ implementation validates:

- Both textures have non-zero dimensions.
- One mip level and one sample.
- `D3D11_USAGE_DEFAULT`.
- The source is BGRA or RGBA.
- The target is BGRA, RGBA, or NV12.
- NV12 target dimensions are even.

Target dimensions and format select scaling and output format. NV12 is wrapped as one R8 luma view and one R8G8 interleaved chroma view over the same resource.

`TextureSlots::prepare` calls this converter while holding the pool's converter mutex, then flushes the immediate context.

### Software NV12 to I420

`SoftwareConverter::new` requires even dimensions representable as `i32`.

`convert` accepts:

- One contiguous NV12 image.
- Y rows first, followed immediately by interleaved UV rows.
- A row pitch that may exceed visible width.
- At least `row_pitch * (height + height / 2)` bytes.

It passes Y and UV pointers with the same row pitch to FFmpeg and allocates the destination I420 frame with 32-byte alignment.

`convert_frame` supports a source FFmpeg `AVFrame` with separate Y and UV pointers.

## Collaborators

| Collaborator     | Interaction                                                |
| ---------------- | ---------------------------------------------------------- |
| WGC              | Supplies BGRA capture texture                              |
| `TextureSlots`   | Provides reusable NV12 target and serializes converter use |
| NVENC/QSV        | Consume the resulting NV12 texture directly                |
| Software encoder | Calls `to_buffer`, then uses NV12-to-I420 conversion       |
| `Graphics`       | Guarantees textures and converter use the same device      |

## Invariants and Failure Handling

- Hardware conversion is GPU-only; there is no implicit CPU fallback.
- Source and target must belong to the converter's device.
- Hardware conversion is not `Sync`; the slot pool's mutex serializes use.
- Unknown source formats and invalid D3D11 resource layouts return typed errors.
- A partially created C++ converter can be destroyed safely.
- Software conversion does not retain source or destination buffers.
- Invalid pitch, insufficient bytes, and non-even geometry are rejected.

## Change Checklist

```powershell
cargo build -p nictus-agent
cargo clippy -p nictus-core --all-targets -- -D warnings
cargo test -p nictus-core --doc
```

Format, color, and hardware compatibility must be validated by the user on a real encoder path.

## Related Documents

- [Textures and slots](../hal/textures.md)
- [Video capture](../capture/video.md)
- [Encoder backends](../codec/encoder-backends.md)
