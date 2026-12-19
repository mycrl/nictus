# HAL Graphics

> `Graphics` owns the one D3D11 device and immediate context shared by capture, D3D11VA decoding, D3D11 rendering, VideoProcessor conversion, and FFmpeg hardware encoding.

## Read This When

Read this page before changing adapter enumeration, D3D11 flags, multithread behavior, device handles passed to FFmpeg, or engine adapter interop.

## Responsibilities

- Enumerate DXGI adapters and software/hardware metadata.
- Create a D3D11 device on the system default or a requested adapter.
- Enable BGRA, video, and multithread-protected support.
- Expose the device and immediate context to HAL-owned collaborators.
- Transfer separately retained COM references to FFmpeg when required.

## Source Map

| Item                     | Path                                   |
| ------------------------ | -------------------------------------- |
| Module facade            | `core/src/graphics/mod.rs`           |
| D3D11 device             | `core/src/graphics/d3d11.rs`   |
| Texture facade           | `core/src/graphics/texture.rs` |
| Adapter selection        | `core/src/graphics/adapter.rs` |
| Hardware converter       | `core/src/convert/video.rs`    |

## Design

### One Device per Nictus Instance

The SDK does not support copying raw textures between devices. Capture, decoding, rendering, conversion, and hardware encoding must use the same `Arc<Graphics>`.

`Nictus` delegates device placement to `graphics::adapter::AdapterSelector` and shares the resulting `Arc<Graphics>` across sender and receiver sessions. Engine integrations that already own a device must create Nictus on the same DXGI adapter LUID.

### Multithread Protection

Capture, decoder, renderer, and encoder work can reach the shared immediate context from different threads. `Graphics::create` obtains `ID3D11Multithread` and calls `SetMultithreadProtected(true)`.

This protects command submission. Each `HardwareConverter` is additionally
serialized by its owning mutex because its processor state is intentionally not
`Sync`.

### Adapter Metadata

`AdapterInfo` includes:

- `AdapterLuid`.
- Adapter description.
- Vendor and device IDs.
- Dedicated video memory.
- Software-adapter flag.

## Implementation

### Adapter Selection

`AdapterSelector::available_adapters()` creates a DXGI factory and enumerates `IDXGIAdapter1` entries. `Graphics::new_for_adapter()` enumerates until the requested LUID matches.

`graphics::adapter::AdapterSelector` interprets `AdapterSelection`:

- `SystemDefault` calls `Graphics::new()`.
- `Name` filters adapters by description and prefers the matching adapter with the most dedicated video memory.
- `Auto` chooses the hardware adapter with the most dedicated video memory.
- `Luid` calls `Graphics::new_for_adapter()`.

### Device Creation

`D3D11CreateDevice` uses:

```text
Flags:
  D3D11_CREATE_DEVICE_BGRA_SUPPORT
  D3D11_CREATE_DEVICE_VIDEO_SUPPORT

Feature levels:
  D3D_FEATURE_LEVEL_11_1
  D3D_FEATURE_LEVEL_11_0
```

When an explicit DXGI adapter is supplied, the driver type is `D3D_DRIVER_TYPE_UNKNOWN`; otherwise it is `D3D_DRIVER_TYPE_HARDWARE`.

The constructor verifies that both device and context were returned, then resolves the actual adapter LUID from `IDXGIDevice`.

### Native Handle Transfer

`retain_device_handle()` and `retain_context_handle()` create separate retained COM references and return raw pointers inside `ManuallyDrop`. The receiving FFmpeg D3D11 device context owns and releases those references.

Internal FFmpeg bridges must not treat these pointers as borrowed handles.

## Collaborators

| Collaborator       | Access                                                |
| ------------------ | ----------------------------------------------------- |
| WGC                | Creates capture API on the shared device/context      |
| Sender texture pool | Creates NV12 targets on the same device              |
| `VideoProcessor`   | Converts textures and scales on the shared device     |
| FFmpeg NVENC/QSV   | Receives retained device/context handles as required  |
| FFmpeg D3D11VA     | Decodes into the shared device/context                |
| `ReceiverRenderer` | Creates a DXGI swap chain and video processor         |
| Engine integration | Uses `new_for_adapter` to align with engine resources |

## Invariants and Failure Handling

- Raw textures are never shared or copied between D3D11 devices.
- The shared immediate context is multithread-protected.
- Hardware conversion remains serialized through its converter mutex.
- Missing device or immediate context is an error, not an optional state.
- Retained native handles transfer ownership and must be released exactly once by the receiving native owner.
- The Graphics value stays alive through `Arc` references held by textures and sessions.

## Change Checklist

```powershell
cargo build -p nictus-agent
cargo clippy -p nictus-core --all-targets -- -D warnings
```

Adapter placement, engine texture sharing, and hardware-specific behavior require user validation on Windows.

## Related Documents

- [Textures and slots](textures.md)
- [Native instance and adapter selection](../sdk/instance-and-lifecycle.md)
- [Encoder backends](../codec/encoder-backends.md)
