# Video Conversion

> `HardwareConverter` uses the Windows D3D11 Video Processor to scale and convert GPU textures, while `SoftwareConverter` turns downloaded NV12 frames into FFmpeg I420 frames for the CPU encoder.

## Read This When

Read this page before changing color formats, color spaces, scaling, D3D11 video-processor setup, texture requirements, NV12 downloads, or software-encoder conversion.

## Responsibilities

- Convert and scale BGRA/RGBA D3D11 textures through `ID3D11VideoProcessor`.
- Produce BGRA, RGBA, or NV12 target textures in one video-processor blit.
- Convert same-device textures into CPU-readable NV12 frame buffers.
- Convert row-padded NV12 into FFmpeg-owned I420 planes for software encoding.
- Reject unsupported formats, resource layouts, dimensions, and device combinations.

## Source Map

| Item                                | Path                                        |
| ----------------------------------- | ------------------------------------------- |
| Hardware, download, and CPU helpers | `core/sender/src/convert/video.rs`          |
| Shared D3D11 device                 | `core/sender/src/graphics/mod.rs`           |
| Media textures and reusable pools   | `core/sender/src/media/`                    |
| Software encoder                    | `core/sender/src/codec/encoder/Fallback.rs` |

## Design

### D3D11 Video Processor

`HardwareConverter` is a Rust wrapper around the Windows D3D11 Video API. It
does not use libplacebo, a C++ bridge, or a custom shader pipeline.

The converter retains:

- `ID3D11VideoDevice`.
- `ID3D11VideoContext`.
- `ID3D11VideoContext1` for color-space selection.
- One reusable processor state for the current input and output dimensions.

Creating the converter requires the D3D11.1 video interfaces
(`ID3D11VideoContext1` and `ID3D11VideoProcessorEnumerator1`). Creation fails
with a typed error when those interfaces are unavailable.

The processor enumerator and `ID3D11VideoProcessor` are created lazily. They are
reused while both input and output dimensions remain unchanged and recreated
when either side changes size. Each call still creates short-lived input and
output views for the supplied textures.

The content descriptor uses progressive frames, a `60/1` input/output frame
rate, and `D3D11_VIDEO_USAGE_PLAYBACK_NORMAL`. The actual frame cadence remains
owned by capture and encoding; the processor descriptor supplies the content
geometry required by D3D11.

### Color Interpretation

RGB input uses:

```text
DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709
```

NV12 output uses:

```text
DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709
```

RGB-to-RGB conversion keeps the full-range RGB color space. Before every blit,
the converter checks both independent format support and the requested
input/output format-and-color-space conversion through the processor enumerator.

### Texture Download and CPU Path

`TextureDownloader` and `Texture::to_buffer` expose two equivalent download
shapes:

- For BGRA/RGBA input, GPU-convert and scale into a temporary NV12 texture.
- For NV12 input with matching dimensions, use the texture directly.

The NV12 resource is copied into a staging texture, mapped for CPU reads, and
copied once into a `FrameBuffer` that preserves D3D11 row and depth pitch.

`SoftwareConverter` uses FFmpeg `sws_getContext` once for one fixed size and
repeatedly converts NV12 to `AV_PIX_FMT_YUV420P` with bilinear scaling. It
reuses the context but allocates a new destination `AVFrame` buffer for each
conversion.

## Implementation

### Hardware Conversion

`HardwareConverter::new` accepts the original D3D11 device and immediate
context and casts them to the D3D11 Video interfaces. It retains those COM
interfaces rather than an `Arc<Graphics>` and does not create another graphics
device. `Graphics` constructs the converter once and owns it directly inside a
`Mutex`; textures, pools, and downloaders borrow it through their existing
`Arc<Graphics>`.

`HardwareConverter::convert`:

1. Reads the source and target `D3D11_TEXTURE2D_DESC` values.
2. Validates dimensions, mip count, sample count, usage, and supported formats.
3. Ensures a video processor exists for the current input/output dimensions.
4. Checks format support and input-to-output color conversion support.
5. Creates a video-processor input view and output view.
6. Sets progressive frame format, source/destination rectangles, and both color
   spaces.
7. Calls `ID3D11VideoContext::VideoProcessorBlt`.
8. Releases both views before returning.

Hardware input formats:

- `DXGI_FORMAT_B8G8R8A8_UNORM`
- `DXGI_FORMAT_R8G8B8A8_UNORM`

Hardware output formats:

- `DXGI_FORMAT_B8G8R8A8_UNORM`
- `DXGI_FORMAT_R8G8B8A8_UNORM`
- `DXGI_FORMAT_NV12`

Source and target textures must be non-zero, single-mip, single-sample,
`D3D11_USAGE_DEFAULT` resources. NV12 target dimensions must be even. Texture
slots provide both render-target and shader-resource bind flags.

`Graphics` creates one `HardwareConverter`; `TexturePool`, `NativeTexture`, and
`TextureDownloader` reuse that single instance. `TexturePool::prepare` and
`Texture::convert_to_raw` lock the mutex on `Graphics` while converting; the
pool flushes the immediate context after conversion.

### CPU NV12 to I420

`SoftwareConverter::new` requires even dimensions representable as `i32`.

`convert` accepts:

- One contiguous NV12 image.
- Y rows first, followed immediately by interleaved UV rows.
- A row pitch that may exceed visible width.
- At least `row_pitch * (height + height / 2)` bytes.

It passes Y and UV pointers with the same row pitch to FFmpeg and allocates the
destination I420 frame with 32-byte alignment.

`convert_frame` supports a source FFmpeg `AVFrame` with separate Y and UV
pointers.

## Collaborators

| Collaborator        | Interaction                                                    |
| ------------------- | -------------------------------------------------------------- |
| `Graphics`          | Owns the shared D3D11 device, context, and adapter             |
| WGC                 | Supplies BGRA capture texture                                  |
| `TexturePool`       | Provides reusable NV12 targets and serializes converter access |
| NVENC/QSV           | Consume the resulting NV12 texture directly                    |
| Software encoder    | Downloads NV12 with `to_buffer`, then converts NV12 to I420    |
| `TextureDownloader` | Provides the same download operation as a standalone helper    |

## Invariants and Failure Handling

- Hardware conversion uses only the shared D3D11 `Graphics` device.
- Hardware conversion has no implicit CPU or WARP fallback.
- `HardwareConverter` is `Send` but intentionally not `Sync`; the slot pool's
  mutex serializes access.
- Source and target textures must use the converter's device.
- Processor state is reused only while input and output dimensions match.
- Unsupported formats, invalid D3D11 resource layouts, odd NV12 dimensions, and
  failed format checks return typed `HardwareConverterError` values.
- Input and output views are released on every conversion path.
- Software conversion does not retain source or destination buffers.
- Invalid pitch, insufficient bytes, and non-even geometry are rejected.

## Change Checklist

```powershell
cargo build -p nictus-agent
cargo clippy -p nictus-core --all-targets -- -D warnings
cargo test -p nictus-core --doc
```

Format, color, scaling, and hardware compatibility must be validated by the user
on a real encoder path.

## Related Documents

- [Textures and pools](CoreSenderMediaTextures.md)
- [Video capture](CoreSenderCaptureVideo.md)
- [Encoder backends](CoreSenderCodecEncoderBackends.md)
