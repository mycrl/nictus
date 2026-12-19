# Video Conversion

> Video conversion has one GPU-only path for RGB capture into NV12 encoding surfaces and one CPU path for row-padded NV12 into FFmpeg I420 frames.

## Read This When

Read this page before changing color format, color range, chroma location, scaling, software fallback, or D3D11 texture requirements.

## Responsibilities

- Convert and scale BGRA/RGBA D3D11 textures through `ID3D11VideoProcessor`.
- Produce NV12 textures directly in reusable sender slots.
- Convert row-padded NV12 into FFmpeg-owned I420 planes for software encoding.
- Reject formats or resources the native converter cannot process safely.

## Source Map

| Item                                | Path                                        |
| ----------------------------------- | ------------------------------------------- |
| Rust hardware and software wrappers | `core/src/convert/video.rs`          |
| Texture slots                       | `core/src/sender/texture_slots.rs`   |
| Software encoder                    | `core/src/codec/encoder/fallback.rs` |

## Design

### Hardware Path

`HardwareConverter::new` accepts the shared `Arc<Graphics>` and obtains the
video device, immediate video context, and D3D11.1 color-space interfaces from
that owner. It owns one reusable `ID3D11VideoProcessorEnumerator` and
`ID3D11VideoProcessor` for the current input and output dimensions. A dimension
change replaces that processor state.

Each call creates temporary input and output video-processor views over the
caller-owned textures. The processor receives the complete source rectangle and
writes the complete target rectangle, so one blit performs format conversion
and scaling.

### Color Interpretation

RGB capture input is described to the video processor as:

```text
RGB, full range, gamma 2.2, BT.709 primaries
```

NV12 output is described as:

```text
BT.709, limited range, 4:2:0, chroma location left
```

`ID3D11VideoContext1::VideoProcessorSetStreamColorSpace1` and
`VideoProcessorSetOutputColorSpace1` set these values explicitly. RGB targets
retain the RGB color space instead.

### CPU Path

`SoftwareConverter` uses FFmpeg `sws_getContext` once for one fixed size and repeatedly converts NV12 to `AV_PIX_FMT_YUV420P` with bilinear scaling. It reuses the context but allocates a new destination `AVFrame` buffer for each conversion.

## Implementation

### Hardware Conversion

`HardwareConverter::new` casts the graphics device and immediate context to the
D3D11 video interfaces. `convert` validates:

- Both textures have non-zero dimensions.
- One mip level and one sample.
- `D3D11_USAGE_DEFAULT`.
- The source is BGRA or RGBA.
- The target is BGRA, RGBA, or NV12.
- NV12 target dimensions are even.

The processor enumerator must report the source format as an input and the
target format as an output, and it must accept the input-to-output format and
color-space conversion. Unsupported devices and formats return
`HardwareConverterError`; there is no silent software fallback.

The input view addresses mip zero and array slice zero. The output view
addresses mip zero. `VideoProcessorBlt` performs the complete conversion into
the caller-owned target.

`TextureSlots::prepare` calls this converter while holding the pool's converter mutex, then flushes the immediate context.

`TextureDownloader` owns a separate converter for software-encoder readback. It downloads a common `Texture` into row-padded NV12 before `SoftwareConverter` creates FFmpeg I420 planes.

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
| Software encoder | Downloads via `TextureDownloader`, then converts NV12 to I420 |
| `Graphics`       | Guarantees textures and converter use the same device      |

## Invariants and Failure Handling

- Hardware conversion is GPU-only; there is no implicit CPU fallback.
- Source and target must belong to the converter's device.
- Hardware conversion is not `Sync`; each owner serializes access to its converter.
- Unknown source formats and invalid D3D11 resource layouts return typed errors.
- Video processing interface creation and format compatibility are checked at
  runtime rather than inferred from the D3D11 feature level.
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
