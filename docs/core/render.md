# Core Renderer

> The core owns the D3D11 swap chain, hardware NV12 conversion, optional NVIDIA RTX Video Super Resolution, aspect scaling, and presentation.

## Source Map

| Item                | Path                          |
| ------------------- | ----------------------------- |
| Renderer            | `core/src/receiver/render.rs`          |
| Enhancement API     | `core/src/receiver/render/enhancement.rs` |
| RTX VSR stage       | `core/src/receiver/render/rtx_video.rs` |
| Native RTX bridge   | `core/cxx/rtx_video/` |
| High-level receiver | `core/src/receiver/mod.rs` |
| D3D11 graphics      | `core/src/graphics/mod.rs`    |

## Design

- `ReceiverRenderer` creates an `IDXGISwapChain1` on the `ID3D11Device` shared with capture, encoding, and decoding.
- The session worker obtains the window's Win32 handle through winit's cross-thread extension because the window is created and owned by the host event-loop thread. The renderer keeps the `Arc<Window>` alive for the entire swap-chain lifetime.
- The swap chain uses BGRA8, two buffers, flip-discard presentation, no vertical synchronization, and DXGI's default one-frame maximum latency.
- Hardware-decoded NV12 textures are passed directly to an `ID3D11VideoProcessor`, which performs color conversion and aspect-preserving scaling into the back buffer.
- Software I420 frames are converted to BGRA on the CPU, uploaded into a reusable dynamic texture, and presented through the same video processor.
- Enhancement is disabled by default. `Receiver::set_video_enhancement` and
  `ReceiverRenderer::set_video_enhancement` dynamically enable, disable, or
  change the VSR quality without recreating the decoder or WebRTC session.
- When enhancement is active and the aspect-fitted output is at least as large
  as the decoded frame, VideoProcessor converts the decoded frame into a
  source-sized RGBA8 texture. NVIDIA RTX VSR reconstructs it into a target-sized
  RGBA8 texture with render-target, shader-resource, and unordered-access
  bindings. The final VideoProcessor blit presents that texture into the swap
  chain with the normal aspect-fit rectangle.
- If the window target is smaller than the decoded frame, the enhanced path is
  skipped because VSR is not a downscaler. If SDK initialization or evaluation
  fails, the renderer logs the cause, switches its state to `Unavailable`, and
  renders the current and subsequent frames through the direct path.
- Every enhancement resource belongs to the same `Graphics` device and
  immediate context as decoding and presentation. No shared handles, secondary
  graphics API, CPU readback, or decoded-frame lease changes are introduced.
- No wgpu or D3D12 device is created; the receiver uses the same `Graphics` instance as the sender.

## Invariants

- A decoded D3D11 texture must belong to the renderer's shared `Graphics` device.
- The renderer clears and presents a black frame when no decoded frame is available.
- Window resize releases back-buffer views before calling `ResizeBuffers` and recreates the renderer state for the new dimensions.
- `Receiver::handle_window_event` forwards resize and redraw events into the
  renderer; applications only create and own the native window and event loop.
- The D3D11 video processor is required; a device without it is reported as an initialization error.
- NVIDIA RTX Video enhancement is disabled by default at runtime, while its
  bridge is a normal build dependency prepared by `node build.js setup`.
- The NVIDIA SDK headers, libraries, and runtime DLL are not part of this
  repository. They are supplied through the external RTX Video SDK.
