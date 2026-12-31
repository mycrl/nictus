# Native Sender Overview

> `core/sender` is the source-agnostic Windows capture and WebRTC sender SDK; its modules separate public session orchestration from capture, GPU, codec, transport, and input mechanics.

## Read This When

Read this page before changing crate-level responsibilities, adding a module, or deciding where a new capability belongs.

## Responsibilities

The crate provides:

- Process initialization and shutdown for WinRT, librtc, and logging.
- One shared D3D11 Graphics device per `Nictus` instance.
- A source-agnostic `MediaSession` that accepts native video and audio frames.
- A capture adapter that attaches WGC monitor/window video, WASAPI audio, and browser input.
- D3D11 graphics texture ownership and reusable texture slots.
- FFmpeg hardware and software encoders with runtime probing.
- A safe Rust wrapper over the librtc C ABI.
- Keyboard and mouse injection through a USB/IP HID device.

## Source Map

| Module          | Entry point                          | Responsibility                                               |
| --------------- | ------------------------------------ | ------------------------------------------------------------ |
| Public SDK      | `core/sender/src/lib.rs`             | `initialize`, `shutdown`, `Nictus`, adapter selection        |
| Session         | `core/sender/src/session/mod.rs`     | Source-agnostic WebRTC session and signaling state           |
| Session capture | `core/sender/src/session/capture.rs` | Monitor/window capture, system audio, and input attachment   |
| Session encoder | `core/sender/src/session/encoder.rs` | FFmpeg backends exposed through WebRTC codec interfaces      |
| Capture         | `core/sender/src/capture/`           | WGC, audio loopback, snapshots, runtime                      |
| Graphics        | `core/sender/src/graphics/`          | Adapter enumeration and shared D3D11 device/context          |
| Media           | `core/sender/src/media/`             | Video/audio frames, textures, CPU buffers, and texture pools |
| Convert         | `core/sender/src/convert/`           | D3D11 Video Processor and FFmpeg conversion                  |
| Codec           | `core/sender/src/codec/`             | Frame types, probe cache, encoder facade, backends           |
| RTC             | `core/sender/src/rtc/`               | Rust WebRTC wrappers and C ABI                               |
| Input           | `core/sender/src/input/`             | Input protocol and USB/IP HID injection                      |
| Engine ABI      | `core/sender/src/ffi/`               | Stable sender C ABI for engine-owned capture and input       |
| Unreal adapter  | `plugins/unreal`                     | D3D12 shared ring, C++ wrapper, and UBT plugin module        |
| Native bindings | `core/sender/src/lib.rs::cxx`        | Generated librtc bindings                                    |

## Design

### Layered Responsibilities

```text
lib
  -> session
    -> encoder
      -> codec
        -> media
          -> graphics
    -> convert
      -> media
    -> rtc
      -> librtc / WebRTC C ABI
    -> capture
      -> crate::capture
      -> crate::input
```

The dependency direction is intentionally shallow:

- `capture` produces graphics textures and PCM chunks.
- `graphics` owns D3D11 device and adapter access.
- `media` owns public video/audio frames, texture lifetime, and reusable
  texture pools.
- `convert` uses the shared graphics device for D3D11 Video Processor blits and
  FFmpeg software conversion.
- `codec` uses graphics textures but does not perform direct D3D11 COM
  orchestration.
- `session::encoder` adapts concrete encoders to WebRTC's encoder interfaces.
- `rtc` owns librtc objects and transport behavior; concrete encoders are injected.
- `session` combines tracks, signaling, codecs, and input without knowing
  monitor or window capture.
- `session::capture` is an adapter over the core session, capture, and input.

### Generated Native Boundary

`cxx` contains generated librtc bindings and is hidden from normal
documentation. Rust modules wrap it so unsafe pointer ownership and callback
lifetimes remain concentrated near the ABI.

## Implementation

The normal capture-backed application path is:

1. Call `nictus_core::initialize()`.
2. Create `Nictus` with an adapter selection policy.
3. Create a `MediaSession` with `create_media_session` when the application
   produces frames itself.
4. Or create a capture-backed `CaptureMediaSession` with
   `create_capture_media_session`,
   passing `CaptureInfo::Monitor(monitor)` or `CaptureInfo::Window(window)`.
5. Exchange SDP and ICE through the application's signaling transport.
6. Produce media video frames and S16 audio frames until shutdown.

Engines can bypass capture sessions and retain `MediaSession::publisher()`, then publish their own `VideoFrame` and `AudioFrame` values.

The Unreal adapter uses the same source-agnostic path. It copies a D3D12 render
target into a shared texture ring, while Core opens that resource through its
current D3D11 device, converts BGRA8 to NV12, and feeds the regular encoder
factory. The adapter never depends on Gateway or acts as an Agent.

## Collaborators

| Consumer           | Contract                                                                                                                |
| ------------------ | ----------------------------------------------------------------------------------------------------------------------- |
| `app/agent`        | Loads JSON configuration, owns one `Nictus` for monitor capture, and relays game sessions through the named-pipe bridge |
| Engine integration | Creates `Nictus`, optionally with a known adapter LUID, and submits native frames                                       |
| Codec backend      | Receives graphics textures and returns encoded packets                                                                  |
| librtc             | Receives tracks, MediaStream frames, data channels, and observer callbacks                                              |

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

- [SDK index](CoreSenderSdkIndex.md)
- [End-to-end flows](ArchitectureFlows.md)
- [Lifecycle and threading](ArchitectureLifecycle.md)
