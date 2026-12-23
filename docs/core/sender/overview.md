# Native Sender Overview

> `core/sender` is the source-agnostic Windows capture and WebRTC sender SDK; its modules separate public session orchestration from capture, GPU, codec, transport, and input mechanics.

## Read This When

Read this page before changing crate-level responsibilities, adding a module, or deciding where a new capability belongs.

## Responsibilities

The crate provides:

- Process initialization and shutdown for WinRT, librtc, and logging.
- One shared D3D11 Graphics device per `Nictus` instance.
- A source-agnostic `MediaSession` that accepts native video and audio frames.
- A desktop adapter that attaches WGC video, WASAPI audio, and browser input.
- D3D11 graphics texture ownership and reusable texture slots.
- FFmpeg hardware and software encoders with runtime probing.
- A safe Rust wrapper over the librtc C ABI.
- Keyboard and mouse injection through a USB/IP HID device.

## Source Map

| Module          | Entry point                   | Responsibility                                          |
| --------------- | ----------------------------- | ------------------------------------------------------- |
| Public SDK      | `core/sender/src/lib.rs`      | `initialize`, `shutdown`, `Nictus`, adapter selection   |
| Session         | `core/sender/src/session.rs`  | Source-agnostic WebRTC session and signaling state      |
| Desktop         | `core/sender/src/desktop.rs`  | Desktop capture, system audio, and input attachment     |
| Capture         | `core/sender/src/capture/`    | WGC, audio loopback, snapshots, runtime                 |
| Graphics        | `core/sender/src/graphics/`   | Device, texture, conversion target, and slot leasing    |
| Convert         | `core/sender/src/convert/`    | D3D11 Video Processor and FFmpeg conversion             |
| Codec           | `core/sender/src/codec/`      | Frame types, probe cache, encoder facade, backends      |
| Adapter         | `core/sender/src/adapter.rs`  | FFmpeg backends exposed through WebRTC codec interfaces |
| Streamer        | `core/sender/src/streamer/`   | Rust WebRTC wrappers and C ABI                          |
| Input           | `core/sender/src/input/`      | Input protocol and USB/IP HID injection                 |
| Engine ABI      | `core/sender/src/ffi/`        | Stable sender C ABI for engine-owned capture and input  |
| Unreal adapter  | `plugins/unreal`              | D3D12 shared ring, C++ wrapper, and UBT plugin module   |
| Native bindings | `core/sender/src/lib.rs::cxx` | Generated librtc bindings                               |

## Design

### Layered Responsibilities

```text
lib / desktop
  -> session
    -> adapter
      -> codec
        -> graphics
          -> convert
    -> streamer
      -> librtc / WebRTC C ABI

desktop
  -> capture
  -> input
```

The dependency direction is intentionally shallow:

- `capture` produces graphics textures and PCM chunks.
- `graphics` owns D3D11 COM access, texture lifetime, and reusable slot leasing.
- `convert` uses the shared graphics device for D3D11 Video Processor blits and
  FFmpeg software conversion.
- `codec` uses graphics textures but does not perform direct D3D11 COM
  orchestration.
- `streamer` owns librtc objects and transport behavior; concrete encoders are injected.
- `session` combines tracks, signaling, codecs, and input without knowing desktop capture.
- `desktop` is an adapter over `session`, `capture`, and `input`.

### Generated Native Boundary

`cxx` contains generated librtc bindings and is hidden from normal
documentation. Rust modules wrap it so unsafe pointer ownership and callback
lifetimes remain concentrated near the ABI.

## Implementation

The normal desktop application path is:

1. Call `nictus_core::initialize()`.
2. Create `Nictus` with an adapter selection policy.
3. Optionally create a source-agnostic `MediaSession`.
4. Or create a `DesktopMediaSession`, which builds a core session with the shared encoder-selection policy, then attaches capture, audio, and input.
5. Exchange SDP and ICE through the application's signaling transport.
6. Produce graphics-backed video frames and S16 audio frames until shutdown.

Engines can bypass `desktop` and retain `MediaSession::media()`, then submit their own `VideoFrame` and `AudioFrame` values.

The Unreal adapter uses the same source-agnostic path. It copies a D3D12 render
target into a shared texture ring, while Core opens that resource through its
current D3D11 device, converts BGRA8 to NV12, and feeds the regular encoder
factory. The adapter never depends on Gateway or acts as an Agent.

## Collaborators

| Consumer           | Contract                                                                                                            |
| ------------------ | ------------------------------------------------------------------------------------------------------------------- |
| `app/agent`        | Parses command-line options, owns `Nictus`, adapts Gateway signals, and runs each session on its own runtime thread |
| Engine integration | Creates `Nictus`, optionally with a known adapter LUID, and submits native frames                                   |
| Codec backend      | Receives graphics textures and returns encoded packets                                                              |
| librtc             | Receives tracks, MediaStream frames, data channels, and observer callbacks                                          |

## Invariants and Failure Handling

- The crate does not depend on Gateway, protorpc, Broker state, or Console UI.
- One Nictus instance uses one Graphics device for capture, conversion, and encoding.
- Capture-backed video refuses a software encoder because WGC frames originate as D3D11 textures.
- Hardware and software encoder implementations do not silently fall back into each other.
- Public operations return typed errors; process-level initialization returns `false` when setup fails.
- `shutdown()` requires every WebRTC object to be destroyed first.

## Change Checklist

```powershell
cargo build -p nictus-agent
cargo clippy -p nictus-core -p nictus-agent -p nictus-broker -p nictus-gateway --all-targets -- -D warnings
cargo test -p nictus-core --doc
```

Format changed Rust with scoped `cargo fmt`. Rebuild the native librtc bridge when `core/sender/cxx/rtc.h` changes.

## Related Documents

- [SDK index](sdk/README.md)
- [End-to-end flows](../../architecture/flows.md)
- [Lifecycle and threading](../../architecture/lifecycle.md)
