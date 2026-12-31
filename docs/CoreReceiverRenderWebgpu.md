# WebGPU Renderer

> The WebGPU backend consumes decoded `VideoFrame`s through `MediaStreamTrackProcessor`, copies each frame into a reusable GPUTexture, optionally runs application GPU work, and presents it to an aspect-fitted canvas.

## Read This When

Read this page before changing WebGPU initialization, frame sampling, texture formats, shaders, resizing, frame processors, wake locks, or teardown.

## Responsibilities

- Probe WebGPU prerequisites with bounded initialization time.
- Configure the application canvas.
- Consume the inbound video track without a hidden `<video>`.
- Copy each decoded frame into a reusable GPU texture.
- Run optional application processing.
- Present into the canvas with aspect-fit viewport.
- Manage screen wake lock.

## Source Map

| Item                     | Path                                                         |
| ------------------------ | ------------------------------------------------------------ |
| Media output             | `core/receiver/src/output/output.ts`                        |
| Video renderer           | `core/receiver/src/output/video/renderer.ts`                |
| Audio renderer           | `core/receiver/src/output/audio/renderer.ts`                |
| Presentation pipeline    | `core/receiver/src/output/video/pipeline.ts`                |
| Shader assets and loader | `core/receiver/src/output/video/shaders/`                   |
| Viewport                 | `core/receiver/src/output/video/viewport.ts`                |
| Wake lock                | `core/receiver/src/output/presentation.ts`                  |

## Design

### Explicit GPU Copy

The steady-state path is:

```text
MediaStreamTrackProcessor
  -> VideoFrame
  -> copyExternalImageToTexture
  -> reusable rgba8unorm GPUTexture
  -> optional synchronous processor or ordered asynchronous processor chain
  -> presentation shader
  -> canvas
```

The explicit copy avoids the Chromium/Windows black-output behavior observed from directly importing a `VideoFrame` with `importExternalTexture`. The path does not use a hidden video element, 2D canvas, or CPU readback.

### Drop Instead of Queue

`MediaStreamTrackProcessor` uses `maxBufferSize: 1`. If GPU submission is still in flight, `draw()` returns without consuming extra frames for presentation. This preserves low latency.

An asynchronous processor chain extends that busy interval through every
pending `process()` call and the following presentation submission. New
decoded frames are dropped rather than queued. Enabling is lazy, and a result
is discarded when processing was disabled, the canvas target changed, or the
video track generation was replaced while a processor was pending.

### Initialization Timeout

WebGPU adapter, device, and frame processor initialization use a 5-second timeout. A device request that completes after timeout is destroyed.

## Implementation

### Creation

`MediaOutput.create` creates `WebGpuVideoRenderer` and `WebAudioRenderer`.
`WebGpuVideoRenderer.create` checks:

- `navigator.gpu`.
- `MediaStreamTrackProcessor`.
- Adapter availability.
- Device creation.
- Optional processor initialization.
- The provider returns a canvas with a WebGPU context.

It configures the context with the preferred canvas format and `alphaMode: "opaque"`, then creates and validates the presentation pipeline.

Missing browser capabilities, initialization failures, and incorrect
application output contracts all fail session creation directly. There is no
video-element fallback.

### Track Consumption

`MediaOutput` binds the incoming `MediaStream`, sends the latest video track
to `WebGpuVideoRenderer` and the latest audio track to `WebAudioRenderer`, and
lets the video renderer start one reader loop per track generation.

Changing or ending a video track:

- Cancels the previous reader.
- Increments generation.
- Prevents old loops from presenting later frames.
- Releases the wake lock when no video is active.

### Frame Draw

`draw`:

1. Returns if a previous GPU submission is active.
2. Reads `displayWidth` and `displayHeight`.
3. Applies any pending canvas resize while frame data is available.
4. Computes an aspect-fit viewport.
5. Creates a command encoder and gets the current canvas texture.
6. Ensures a reusable source texture of matching size.
7. Copies the `VideoFrame` with `copyExternalImageToTexture`.
8. Runs the optional synchronous processor, or feeds the source through every
   enabled asynchronous processor in configured order.
9. Encodes a fullscreen triangle sampling only the final processor texture.
10. Submits the command buffer and requests a screen wake lock.
11. Clears the GPU-busy flag after queue completion.

The source texture format is `rgba8unorm`; usage includes copy destination, render attachment, and texture binding.

### Canvas Resize

The renderer uses a `ResizeObserver` and window resize events to mark resize pending. The canvas backing size is updated before the next draw, not immediately, to avoid flashing a cleared canvas on a static feed.

Backing size accounts for:

- CSS client size.
- Device pixel ratio.
- Maximum WebGPU 2D texture dimension.

### Audio

Video rendering and audio playback have separate collaborators. Audio tracks
are routed to `WebAudioRenderer` and played through `AudioContext`; see
[Web Audio renderer](CoreReceiverRenderAudio.md).

### Pipeline

The shader uses one fullscreen triangle and a linear sampler with clamp-to-edge addressing. The render pass clears the canvas to black, sets the fitted viewport, and samples the selected source or processed texture.

### Wake Lock

Screen Wake Lock is active only while video frames are being presented. Browsers release the lock when the document becomes hidden; the controller requests it again when the document becomes visible.

### Close

`MediaOutput.close` detaches the stream and closes both renderers. The video
renderer cancels the current reader, releases wake lock, disconnects resize
observation, disposes the application frame processor, destroys the source
texture, unconfigures the canvas context, and destroys the device.

## Collaborators

| Collaborator          | Interaction                                             |
| --------------------- | ------------------------------------------------------- |
| Peer track event      | Supplies decoded video/audio tracks                     |
| Application processor | Runs custom GPU work on the copied source texture       |
| Shader enhancer       | Runs optional asynchronous GPU work before presentation |
| Input controller      | Uses visible canvas aspect-fit geometry                 |
| Audio renderer        | Owns Web Audio playback on an independent track         |

## Invariants and Failure Handling

- No CPU readback or 2D canvas stage exists in steady state.
- A busy GPU submission drops new presentation work.
- Old track generations cannot present after replacement.
- The current canvas texture is always a render attachment.
- Application processors own returned textures.
- Asynchronous enhancement has at most one frame in flight and never queues
  decoded frames.
- Enhancement initialization or processing failure returns to original frames
  without turning into a fatal media error.
- Device loss or uncaptured errors become fatal render errors.
- Media closure disposes external processor resources best effort.

## Change Checklist

```powershell
yarn workspace @nictus/core typecheck
yarn build:console
```

WebGPU adapters, canvas output, frame processors, and wake lock require user validation in the target browser.

## Related Documents

- [Media output service](CoreReceiverRenderOutput.md)
- [Web Audio renderer](CoreReceiverRenderAudio.md)
- [Peer and signaling](CoreReceiverSessionPeerSignaling.md)
