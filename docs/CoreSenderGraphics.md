# Graphics

> `Graphics` owns the one D3D11 device and immediate context shared by capture, D3D11 Video Processor conversion, and FFmpeg hardware encoding.

## Read This When

Read this page before changing adapter enumeration, D3D11 flags, multithread behavior, device handles passed to FFmpeg, or engine adapter interop.

## Responsibilities

- Enumerate DXGI adapters and software/hardware metadata.
- Create a D3D11 device on the system default or a requested adapter.
- Enable BGRA, video, and multithread-protected support.
- Expose the device and immediate context to graphics-owned collaborators.
- Transfer separately retained COM references to FFmpeg when required.

## Source Map

| Item                     | Path                                                     |
| ------------------------ | -------------------------------------------------------- |
| Graphics and adapters    | `core/sender/src/graphics/mod.rs`                        |
| Media textures and pools | `core/sender/src/media/texture.rs` and `texture_pool.rs` |
| Adapter selection policy | `core/sender/src/lib.rs`                                 |
| D3D11 video converter    | `core/sender/src/convert/video.rs`                       |

## Design

### One Device per Nictus Instance

The SDK does not support copying raw textures between devices. Capture, conversion, and hardware encoding must use the same `Arc<Graphics>`.

`Nictus` selects the device and shares its Arc across sessions. Engine integrations that already own a render device must create Nictus on the same DXGI adapter LUID.

### Multithread Protection

Capture and encoder work can reach the shared immediate context from different threads. `Graphics::create` obtains `ID3D11Multithread` and calls `SetMultithreadProtected(true)`.

This protects command submission. `HardwareConverter` casts this device and
context to the D3D11 Video interfaces, but does not retain `Graphics`. Because
the converter is intentionally not `Sync`, access is serialized through its
mutex. `Graphics` owns the converter directly as
`Mutex<HardwareConverter>`; textures and pools borrow it through the shared
`Arc<Graphics>` they already retain. The converter's COM interfaces retain the
underlying D3D11 objects without forming a Rust reference cycle.

### Adapter Metadata

`AdapterInfo` includes:

- `AdapterLuid`.
- Adapter description.
- Vendor and device IDs.
- Dedicated video memory.
- Software-adapter flag.

## Implementation

### Adapter Selection

`available_adapters()` creates a DXGI factory and enumerates `IDXGIAdapter1` entries. `new_for_adapter()` enumerates until the requested LUID matches.

At the SDK layer, `Nictus` interprets `AdapterSelection`:

- `SystemDefault` calls `Graphics::new()`.
- `Name` filters adapters by description and probes encoder availability.
- `Auto` probes hardware adapters and scores usable encoders.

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

Callers must not treat these pointers as borrowed handles.

## Collaborators

| Collaborator        | Access                                                                 |
| ------------------- | ---------------------------------------------------------------------- |
| WGC                 | Creates capture API on the shared device/context                       |
| `TexturePool`       | Creates NV12 targets on the same device                                |
| `HardwareConverter` | Clones device/context video interfaces for D3D11 Video Processor blits |
| FFmpeg NVENC/QSV    | Receives retained device/context handles as required                   |
| Engine integration  | Uses `new_for_adapter` to align with engine resources                  |

## Invariants and Failure Handling

- Raw textures are never shared or copied between D3D11 devices.
- The shared immediate context is multithread-protected.
- Hardware conversion is serialized by the converter mutex owned by `Graphics`.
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

- [Textures and pools](CoreSenderMediaTextures.md)
- [Native instance and adapter selection](CoreSenderSdkInstanceAndLifecycle.md)
- [Encoder backends](CoreSenderCodecEncoderBackends.md)
