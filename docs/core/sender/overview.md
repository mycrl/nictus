# Native Sender Overview

> `core/sender` is the source-agnostic Windows capture and WebRTC sender SDK; its modules separate public session orchestration from capture, GPU, codec, transport, and input mechanics.

## Read This When

Read this page before changing crate-level responsibilities, adding a module, or deciding where a new capability belongs.

## Responsibilities

The crate provides:

- RAII `Runtime` ownership for librtc and logging; WGC workers manage their own WinRT apartments.
- One shared D3D11 Graphics device per `Nictus` instance.
- A source-agnostic `SenderSession` that accepts native video and audio frames.
- A desktop adapter that attaches WGC video, WASAPI audio, and browser input.
- HAL texture ownership and reusable texture slots.
- FFmpeg hardware and software encoders with runtime probing.
- A safe Rust wrapper over the librtc C ABI.
- Keyboard and mouse injection through a USB/IP HID device.

## Source Map

| Module          | Entry point                   | Responsibility                                          |
| --------------- | ----------------------------- | ------------------------------------------------------- |
| Public SDK      | `core/src/lib.rs`      | `Runtime`, `Nictus`, adapter policy                      |
| Session         | `core/src/session.rs`  | Source-agnostic WebRTC session and signaling state      |
| Desktop         | `core/src/sender/desktop.rs`  | Desktop capture, system audio, and input attachment     |
| Capture         | `core/src/sender/capture/`    | WGC, audio loopback, snapshots, runtime                 |
| HAL             | `core/src/graphics/`        | Device, texture, conversion target, and slot leasing    |
| Convert         | `core/src/convert/`    | D3D11 VideoProcessor and FFmpeg conversion              |
| Codec           | `core/src/codec/`      | Frame types, probe cache, encoder facade, backends      |
| Encoder adapter | `core/src/sender/encoder_adapter.rs` | FFmpeg backends exposed through WebRTC codec interfaces |
| Streamer        | `core/src/rtc/`   | Rust WebRTC wrappers and C ABI                          |
| Input           | `core/src/input/`      | Input protocol and USB/IP HID injection                 |
| Native bindings | `core/src/lib.rs::cxx` | Generated streamer bindings                             |

## Design

### Layered Responsibilities

```text
lib / desktop
  -> session
    -> adapter
      -> codec
        -> hal
          -> convert
    -> streamer
      -> librtc / WebRTC C ABI

desktop
  -> capture
  -> input
```

The dependency direction is intentionally shallow:

- `capture` produces HAL textures and PCM chunks.
- `hal` owns D3D11 COM access and texture lifetime.
- `convert` performs frame-format work but does not define media sessions.
- `codec` uses HAL textures but does not perform direct D3D11 COM orchestration.
- `streamer` owns librtc objects and transport behavior; concrete encoders are injected.
- `session` combines tracks, signaling, codecs, and input without knowing desktop capture.
- `desktop` is an adapter over `session`, `capture`, and `input`.

### Generated Native Boundary

`cxx::streamer` contains generated bindings and is hidden from normal
documentation. Rust modules wrap them so unsafe pointer ownership and callback
lifetimes remain concentrated near the ABI. Video conversion uses D3D11
directly from Rust and has no native binding module.

## Implementation

The normal desktop application path is:

1. Create `nictus_core::Runtime`.
2. Create `Nictus` from the runtime with an adapter selection policy.
3. Optionally create a source-agnostic `SenderSession`.
4. Or create a `DesktopSender`, which validates a hardware encoder, builds a core session, then attaches capture, audio, and input.
5. Exchange SDP and ICE through the application's signaling transport.
6. Produce HAL-backed video frames and S16 audio frames until shutdown.

Engines can bypass `desktop` and retain `SenderSession::media()`, then submit their own `VideoFrame` and `AudioFrame` values.

## Collaborators

| Consumer           | Contract                                                                                             |
| ------------------ | ---------------------------------------------------------------------------------------------------- |
| `apps/agent`       | Loads config, owns `Nictus`, adapts Gateway signals, and runs each session on its own runtime thread |
| Engine integration | Creates `Nictus`, optionally with a known adapter LUID, and submits native frames                    |
| Codec backend      | Receives HAL textures and returns encoded packets                                                    |
| librtc             | Receives tracks, MediaStream frames, data channels, and observer callbacks                           |

## Invariants and Failure Handling

- The crate does not depend on Gateway, tonic, Broker state, or Console UI.
- One Nictus instance uses one Graphics device for capture, conversion, and encoding.
- Capture-backed video refuses a software encoder because WGC frames originate as D3D11 textures.
- Hardware and software encoder implementations do not silently fall back into each other.
- Public operations return typed errors; `Runtime::new()` reports librtc initialization failures.
- Every WebRTC object must be destroyed before the final runtime owner is released.

## Change Checklist

```powershell
cargo build -p nictus-agent
cargo clippy -p nictus-core -p nictus-agent -p nictus-broker -p nictus-gateway --all-targets -- -D warnings
cargo test -p nictus-core --doc
```

Format changed Rust with scoped `cargo fmt`. Rebuild the native librtc bridge when `core/cxx/streamer/rtc.h` changes.

## Related Documents

- [SDK index](sdk/README.md)
- [End-to-end flows](../../architecture/flows.md)
- [Lifecycle and threading](../../architecture/lifecycle.md)
