# Native Instance and Lifecycle

> `initialize` prepares process-wide native services, while `Nictus` owns the shared GPU device and creates source-specific media sessions.

## Read This When

Read this page before changing SDK startup, adapter selection, GPU ownership, multiple-session behavior, or shutdown.

## Responsibilities

| Type or function   | Responsibility                                           |
| ------------------ | -------------------------------------------------------- |
| `initialize()`     | Initialize WinRT, librtc, and native log bridges once    |
| `shutdown()`       | Remove log hooks and release process-wide librtc state   |
| `AdapterSelection` | Choose how D3D11 device placement is decided             |
| `Nictus`           | Own the shared `Arc<Graphics>` and create media sessions |

## Source Map

| Item                                | Path                                 |
| ----------------------------------- | ------------------------------------ |
| Public lifecycle                    | `core/sender/src/lib.rs`             |
| WinRT runtime setup                 | `core/sender/src/capture/mod.rs`     |
| librtc initialization and ABI check | `core/sender/src/rtc/mod.rs`         |
| Encoder catalog                     | `core/sender/src/session/encoder.rs` |
| Shared graphics                     | `core/sender/src/graphics/mod.rs`    |

## Design

### Process Initialization

`initialize()` uses an `AtomicBool` to make repeated calls safe:

1. It calls `capture::initialize_runtime()` to retain one process-wide WinRT MTA initialization.
2. It validates the librtc ABI and initializes librtc.
3. It installs FFmpeg and WebRTC log handlers.
4. It marks the SDK initialized only after all setup succeeds.

If initialization fails, the function logs the error and returns `false`. It does not partially mark the SDK as ready.

### Adapter Selection

`AdapterSelection` supports three policies:

| Policy          | Behavior                                                                               |
| --------------- | -------------------------------------------------------------------------------------- |
| `Auto`          | Probe hardware adapters and choose the highest encoder score                           |
| `SystemDefault` | Let D3D11 choose the default hardware device                                           |
| `Name(String)`  | Choose the first best matching non-software adapter by case-insensitive name substring |

`Auto` scores each implementation:

```text
NVIDIA NVENC -> 100 points
Intel QSV    -> 80 points
Software     -> 0 points
```

The chosen device is fixed for the `Nictus` instance lifetime. If no adapter produces a hardware encoder, `Auto` falls back to the Windows default graphics device. A named policy instead returns `AdapterNameNotFound` when no matching usable adapter exists.

### Shared Device Ownership

`Nictus` stores `Arc<Graphics>`. `graphics()` exposes that handle so callers can create codecs or engine resources on the same device. Every session receives a clone of the same Arc.

## Implementation

### Initialization Sequence

```rust
nictus_core::initialize();
let nictus = Nictus::new_with_adapter_selection(AdapterSelection::Auto)?;
```

`Nictus::new*` calls `check_initialized()` before creating Graphics. Calling either session constructor without SDK initialization returns `MediaSessionError::NotInitialized`.

### Session Construction

`Nictus::create_media_session` validates the request, chooses an encoder implementation, creates video and optional audio tracks, creates a peer connection, and installs the observer and input data-channel path.

`Nictus::create_capture_media_session` performs the same core construction and additionally:

1. Selects a monitor or window through `CaptureInfo`.
2. Sets `audio_enabled` according to the capture audio configuration.
3. Attaches WGC, system audio, and optional input after the core session exists.

Capture sessions share the core encoder-selection policy. An explicitly requested `VideoCodec::Fallback` is accepted only for H.264; automatic selection prefers hardware and falls back to x264 only when an H.264 session has no usable hardware encoder. AV1 and HEVC never select a software fallback.

### Shutdown Sequence

```text
drop CaptureMediaSession / MediaSession values
  -> drop all Nictus instances
  -> nictus_core::shutdown()
```

`shutdown()` does not reference-count users. It swaps the global initialized flag, removes logging hooks, and calls librtc shutdown. No new peer connection is supported after that point.

## Collaborators

- `Graphics` owns the D3D11 device and immediate context.
- `VideoCodecCatalog` probes available encoder implementations on that Graphics device.
- `MediaSession` retains the shared Graphics Arc for the lifetime of its encoder factory.
- `CaptureMediaSession` shares the Graphics device with capture texture slots and conversion.

## Invariants and Failure Handling

- Repeated `initialize()` calls return the existing success state.
- A failed initialization returns `false` and must stop application startup.
- Auto selection does not silently choose a software adapter as the best hardware match; it falls back only through the documented default-device branch.
- `new_for_adapter` requires the same adapter as any engine texture that will be shared into Nictus.
- `shutdown()` is invalid while sessions or tracks still exist.
- The SDK normally creates one Nictus instance per process; multiple instances are allowed but each owns a separate Graphics value.

## Change Checklist

- `cargo build -p nictus-agent`
- `cargo test -p nictus-core --doc`
- `cargo clippy -p nictus-core --all-targets -- -D warnings`
- Re-run adapter and encoder probing when changing Graphics or codec discovery.

## Related Documents

- [MediaSession](CoreSenderSdkMediaSession.md)
- [Capture media session](CoreSenderSdkCaptureSession.md)
- [Graphics](CoreSenderGraphics.md)
- [Lifecycle and threading](ArchitectureLifecycle.md)
