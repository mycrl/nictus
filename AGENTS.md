# Nictus Development Guide

Nictus is a low-latency Windows desktop capture and WebRTC streaming SDK.
Applications can use the Rust native SDK and TypeScript console SDK directly;
`apps/agent`, `apps/broker`, and `apps/console` are reference integrations.

## Hard Limits

- Never use vision capabilities, screenshots, image/video inspection, or
  computer-use screen capture.
- If visual confirmation is needed, ask the user to inspect and report it as
  text.
- Prefer logs, command output, DOM data, typed APIs, and structured metrics.
- Do not run destructive Git commands. Check `git status` and `git diff` before
  editing and preserve unrelated worktree changes.

## Module Responsibilities

- `apps/agent`: loads `agent.toml`, registers the agent, maintains heartbeat and
  reconnect, validates advertised codecs against the shared graphics device,
  and runs each media session on its own thread. Media behavior is delegated to
  `core`.
- `apps/broker`: owns the single HTTP server and the console/agent WebSocket
  endpoints. It validates agent capabilities, manages sessions, and caches
  preview snapshots.
- `gateway`: owns transport-neutral protorpc services, agent/session
  signaling types, capability exchange, and public Rust/WASM conversions.
  Protobuf types stay private to the crate.
- `core`: the single `nictus-core` crate. Its modules own the high-level
  `Nictus` instance, shared `Graphics`, source-agnostic `MediaSession`,
  transport-neutral session/signaling types, and SDK lifecycle.
- `core::capture`: owns `windows-capture` WGC and WASAPI capture, frame
  limiting, the capture worker thread, and immediate conversion into HAL
  texture slots.
- `core::hal`: owns the single D3D11 device and immediate context, GPU texture
  wrappers, reusable capture texture slots, libplacebo conversion, NV12→I420
  software conversion support, and texture lifetime. Cross-device sharing is
  intentionally unsupported.
- `core::convert`: owns libplacebo D3D11 conversion and FFmpeg software
  NV12→I420 conversion plus FFmpeg audio conversion.
- `core::codec`: owns media frame types, FFmpeg encoder contexts, hardware frame
  setup, lazy RGB→NV12 conversion, packet output, and frame lifetime. It uses
  `crate::hal::Graphics`/`crate::hal::Texture` and does not perform direct
  D3D11 COM work.
- `core::streamer`: owns librtc, PeerConnection/track objects, WebRTC codec
  interfaces, RTP submission, transport configuration, and the C ABI. Concrete
  encoder factories are injected by the caller.
- `core::input`: owns console-to-agent keyboard and mouse injection, including
  the USB/IP virtual HID server used by usbip-win2.
- `core::desktop`: attaches desktop capture, input, and system audio to the
  source-agnostic session. It must not depend on gateway or protorpc.
- `crates/interop`: temporarily excluded from the Cargo workspace while it is
  migrated to the merged core crate.
- `core/receiver`: owns console Gateway integration, WebRTC sessions, WebGPU and
  video media presentation, optional GPU frame processing, input transport,
  statistics, and adaptive jitter buffering.
- `core/receiver` uses directory namespaces with `index.ts` public boundaries.
  Use semantic directory paths instead of hyphenated filenames.
  Do not introduce a directory when it contains only a single `index.ts`;
  place that module at the parent level instead.
- `apps/console`: supplies session configuration and application-owned output
  elements, then implements UI around SDK-managed media. It must use agent
  capabilities and real stats, never mock agent or media data.

## Main Flows

Video:

```text
shared Graphics device/context
  -> WGC BGRA
  -> FrameLimiter
  -> libplacebo scale/convert directly into an NV12 texture slot
  -> WebRTC VideoAdapter frame drop
  -> injected Rust/FFmpeg encoder factory
  -> WebRTC/RTP
  -> console decode
  -> MediaStreamTrackProcessor
  -> copyExternalImageToTexture
  -> optional WebGPU frame processor
  -> WebGPU canvas or native HTMLVideoElement fallback
```

Control plane:

```text
agent.toml
  -> agent registration and capabilities
  -> broker agent entry
  -> console session request
  -> protorpc signaling
  -> MediaSession using the agent's shared Nictus graphics
```

## Critical Pitfalls

### Textures and Lifetime

- `FrameSink::on_frame` runs on the capture path and must return quickly. Do not
  queue frames, sleep, or block for input/network work.
- Do not clone texture `Arc`s for logs, metrics, or temporary diagnostics.
- `windows-capture` exposes the original WGC texture through
  `Frame::as_raw_texture`; it does not copy frames internally.
- WGC frame textures are valid only during `on_frame_arrived`. After rate
  limiting, render directly into a HAL texture slot before invoking the sink.
- `TextureSlots::prepare` reserves a slot with an atomic CAS before conversion.
  The returned `Texture` owns one slot through `Arc<Slot>` and releases it only
  by the final `Texture` Drop. Callers never acquire or release slots separately.
- If every slot is occupied, drop the newest WGC frame before conversion. Never
  wait, queue, or evict an in-flight texture.
- Capture, conversion, and encoding use the same Graphics immediate context.
  D3D11 command ordering provides synchronization; do not add a per-frame GPU
  query or blocking wait to the Texture handoff path.
- Capture, conversion, and hardware encoding must use the same
  `Arc<hal::Graphics>`. Never copy a raw `ID3D11Texture2D` between devices.
- `Graphics` enables D3D11 multithread protection because capture and encoder
  threads share one immediate context. The libplacebo converter is additionally
  serialized by its internal mutex.
- `Texture` retains `Arc<Graphics>` and owns its COM texture independently.
  Do not add a fixed texture-slot pool without first restoring explicit
  lifetime and reclamation rules.
- Native WebRTC frames carry an opaque Rust-owned texture owner. Ownership moves
  from Rust to C++ and back into the Rust encoder. Only call `Arc::from_raw`
  where the C ABI transfers ownership back; use `release_native_frame_owner`
  when C++ discards a frame.
- Do not manually `AddRef()` a `webrtc::RefCountedObject` immediately before
  returning it through `webrtc::scoped_refptr<T>(raw)`. The scoped pointer
  constructor already adds a reference. A duplicate reference keeps the
  `NativeVideoFrameBuffer` alive forever, which in turn pins its Rust texture
  owner and permanently consumes a slot.
- FFmpeg hardware frames retain the owned `Texture` through an `AVBufferRef`.
  Its `D3D11FrameDescriptor` must remain alive until FFmpeg invokes
  `texture_owner_free`.
- When handing a D3D11 device or immediate context to FFmpeg, transfer a
  separately retained COM reference. FFmpeg releases both pointers when it
  destroys `AVD3D11VADeviceContext`.
- The leading layout of the Rust D3D11 frame descriptor must match
  `AVD3D11FrameDescriptor`: the texture pointer followed by a pointer-sized
  index. FFmpeg reads those fields directly; a `u32` index is incorrect on x64.
- Hardware capture requires a hardware encoder. Do not add an implicit GPU
  upload/download or hardware/software fallback to the media path; the software
  fallback's texture→I420 conversion is an explicit codec path only.
- `Texture::texture_format` currently treats unknown formats as a programming
  error. Validate new formats and extend the HAL mapping before passing them
  through codec code.

### Timestamps and FFmpeg

- `VideoFrame.timestamp_us` is absolute Unix microseconds.
- RTP timestamps use the 90 kHz video clock.
- FFmpeg PTS is derived with `timestamp_us * 90 / 1000`.
- `MediaSessionVideoSink` anchors the WGC clock to Unix time and advances
  repeated/non-monotonic WGC timestamps by at least one microsecond.
- Use negative `AVERROR(EAGAIN)`, not positive `EAGAIN`.
- When FFmpeg delays a packet, keep packet metadata matched to its source frame.
- C++ must copy borrowed encoded bytes or finish `OnEncodedImage` before freeing
  the Rust encoded image.
- Force the first frame after encoder initialization to be a keyframe. Keep
  conversion errors, rate-control updates, and encoder release visible through
  the `codec.lifecycle` diagnostic target.

### Threading, Locks, and Backpressure

- Each agent session uses a dedicated thread and current-thread Tokio runtime.
- Each capture uses a dedicated WGC thread with its own WinRT apartment and
  dispatcher queue. Session startup waits until capture has published its
  control handles or returned an error.
- Use `parking_lot` for normal synchronous locks. Use Tokio locks only when a
  guard must live across `.await`.
- Do not hold codec, texture, slot, or service locks across signaling/network
  waits.
- Drop old/new frames instead of building stale latency queues.
- WebRTC owns source-level frame dropping. Capture keeps its configured output
  fps and publishes fixed-resolution native frames; `VideoAdapter` consumes the
  aggregated sink wants and decides `should_send` before encoding.
- Input is bounded and lower priority. Drop new input when full; never block
  media for input.
- `core::input` starts a loopback USB/IP server, exports one HID keyboard/mouse
  device, and invokes `usbip.exe` to attach it. Report `1` is keyboard input and
  report `2` is relative mouse input. Relative reports are sent unchanged so
  Windows pointer acceleration does not desynchronize an internal position.
  Release held keys and buttons and detach the USB/IP port before shutdown.
- Mouse motion uses relative events only. When the host cursor is visible,
  relative deltas are clipped at the active capture monitor boundary; hidden
  pointers bypass this clipping so games can keep raw pointer capture. Sparse
  position-sync controls may correct a visible cursor at most once per second
  and before button presses. Console wheel `deltaY` is inverted at the Windows
  injection boundary.
- Stop capture before releasing tracks, data channels, peer connections, and
  frames. Call `nictus_core::shutdown()` only after all librtc objects are gone.

### Boundaries and Protocol

- All D3D11 device, texture, conversion, and lifetime work stays in HAL.
- `core::codec` may construct FFmpeg hardware contexts from the HAL device
  handle, but must use HAL APIs for texture access and conversion.
- `core::streamer` must not depend on a concrete FFmpeg codec. Concrete
  `IVideoEncoderFactory` implementations are injected through
  `RTCVideoCodecFactories`; the reference SDK implementations live in
  `core/src/codec/webrtc.rs`.
- Gateway signaling uses protorpc streams; do not add another signaling socket.
- `core` owns its media and signaling types. Applications adapt control
  plane types into `nictus-core`; core must not depend on gateway, protorpc, or
  the gateway interop adapter.
- Public gateway APIs use Rust serde types; generated protobuf types remain
  private.
- A `core/cxx/streamer/rtc.h` layout or semantic change updates both ABI
  version constants. They are currently version 20.
- Agent codecs are advertised only after probing implementations on the shared
  `Graphics` device. Do not advertise a codec that has no usable encoder.
- Resolutions and frame rates come from `agent.toml`. Console bitrate is a
  ceiling; WebRTC recommendations choose the active target.

## Code Style

Leave a blank line after a control-flow block unless it ends an independent
scope and nothing follows it. Separate adjacent control flows.

```cpp
if (a == 0) {
    a = 1;
}

for (auto& a : b) {
}
```

- C++ follows Microsoft style and repository `.clang-format`, using C++20,
  RAII, and explicit ownership.
- Validate ABI version, method tables, contexts, and callbacks at FFI boundaries.
- Rust code preserves `#![warn(missing_docs)]`, documents unsafe behavior, and
  prefers doc tests for public examples.
- Treat `struct` plus `impl` as a class boundary. Avoid single-use helper
  functions and duplicate service protocols.
- Keep `main` thin and keep capture, conversion, codec, streaming, gateway, and
  application responsibilities separate.

## Renderer

- `MediaSessionConfig.output` is an application-owned async element provider.
  The SDK selects WebGPU or video fallback and requests only the element that
  the selected backend needs.
- WebGPU presentation is selected only when `navigator.gpu`,
  `MediaStreamTrackProcessor`, adapter/device creation, and optional frame
  processor initialization all succeed. Video fallback skips frame processing.
- The WebGPU path consumes decoded `VideoFrame`s through
  `MediaStreamTrackProcessor` and copies each frame into a reusable GPUTexture.
  Do not add a hidden video element, CPU readback, or 2D-canvas copy stage.
  The explicit GPU copy avoids Chromium/Windows black output from
  `importExternalTexture(VideoFrame)` while retaining the WebRTC frame path.
- WebGPU canvas playback holds a Screen Wake Lock while presenting frames and
  reacquires it when the document becomes visible again. Native video fallback
  relies on the browser's built-in media playback power management.
- The SDK owns media binding, audio playback, input geometry scaling, and
  renderer shutdown. Applications own mounting and removing the supplied
  canvas or video element.
- `MediaSessionConfig.inputElement` is independent of the render output. It may
  be a wrapper or another layout node. Relative input scaling uses the visible
  canvas/video content and decoded source dimensions.
- WebGPU frame processors receive the copied source `GPUTexture` and return
  their owned presentation `GPUTexture`.
- Keep the agent list compact with thin separators.
- Keep connection-settings state in a dedicated component and restore its saved
  position.
- Pointer Lock follows host cursor visibility. Visible host cursors use native
  browser cursor interaction; hidden host cursors use Pointer Lock.
- Populate latency, RTT, FPS, bitrate, jitter, and loss from real WebRTC stats.

## Verification

Run scoped checks relevant to changed files:

```powershell
cargo build -p nictus-agent
cargo clippy -p nictus-core -p nictus-agent -p nictus-broker -p nictus-gateway `
  --all-targets -- -D warnings
cargo test -p nictus-core --doc
yarn workspace @nictus/core typecheck
yarn build:console
```

Format changed C++ with repository `clang-format` and changed Rust with scoped
`cargo fmt`. Do not proactively start services or run browser/device/audio/video
validation; leave runtime checks to the user and report what remains. If
`core/cxx/streamer/rtc.h` changes, also rebuild the native librtc bridge and
`gateway/dist` when its public bridge changes.
