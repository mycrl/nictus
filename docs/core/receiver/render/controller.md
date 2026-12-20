# Canvas Output Controller

> `MediaOutputController` owns one WebGPU presentation lifecycle over an application-provided canvas without taking DOM ownership away from the application.

## Read This When

Read this page before changing the output-provider contract, frame processor integration, asynchronous video enhancement, canvas validation, audio control, or renderer cleanup.

## Responsibilities

- Accept an application-owned canvas provider.
- Create the video and audio renderers before opening the media session.
- Validate the provider result and configure the canvas for WebGPU.
- Route inbound media streams and tracks to the matching renderer.
- Forward renderer errors and audio state.
- Release SDK bindings while leaving the canvas mounted.

## Source Map

| Item                           | Path                                                               |
| ------------------------------ | ------------------------------------------------------------------ |
| Output controller and types    | `core/receiver/src/render/controller.ts`, `core/receiver/src/render/index.ts` |
| Video enhancement              | `core/receiver/src/enhancement/`                                   |
| Media renderer                 | `core/receiver/src/render/direct/renderer/index.ts`                |
| WebGPU video renderer          | `core/receiver/src/render/direct/renderer/video/index.ts`          |
| Web Audio renderer             | `core/receiver/src/render/direct/renderer/audio.ts`                |
| Session integration            | `core/receiver/src/media/session.ts`                               |

## Design

### Provider Ownership

The application supplies the canvas through:

```ts
type CanvasOutputProvider = () => HTMLCanvasElement | Promise<HTMLCanvasElement>;
```

The SDK calls the provider after probing WebGPU prerequisites. It validates that
the value is an HTML canvas element and claims its WebGPU context. The
application owns mounting, CSS layout, and removal.

### WebGPU Requirement

WebGPU is the only browser presentation path. Missing `navigator.gpu`,
`MediaStreamTrackProcessor`, an adapter, or a device fails session creation
instead of creating a native video fallback.

### Frame Processor Scope

`FrameTextureProcessor` receives:

- The SDK `GPUDevice` once through `initialize`.
- The copied source `GPUTexture` for each frame.
- The SDK command encoder when available.

It returns a presentation texture owned by the processor. The SDK borrows that
texture for the current submission and calls `dispose()` at session shutdown.

`AsyncFrameTextureProcessor` is a separate contract for backends that own their
GPU submissions and complete asynchronously. `MediaSessionConfig` accepts an
ordered `asyncFrameProcessors` list. The renderer passes the decoded source
texture to the first processor, passes every returned texture to the next one,
and presents only the final result.

Only one complete chain runs at a time, so decoded frames are dropped rather
than queued while any processor is pending. A processor must have submitted all
commands needed to produce its returned texture before its promise resolves.
The next processor and final presentation therefore execute after it on the
same GPU queue without the renderer knowing what work the processor performed.

The renderer invokes `initialize()` in chain order on first enable and
`dispose()` in reverse order during retry or shutdown. Rejection in any stage
disables the optional chain and resumes original frames without closing the
session.

`MediaSessionMedia.setVideoEnhancementEnabled` controls this stage after the
session opens. Initialization is lazy and runs only on the first enable.
Disabling increments a generation token so an in-flight result cannot appear
after the user has selected the original path. State changes are reported
through `enhancementstatechange`.

`VideoEnhancer` is one external processor implementation, with ONNX Runtime
WebGPU encapsulated behind it. Applications configure its model URL, `URL`, or
loader explicitly. The first enable fetches and initializes the model; later
disable and enable operations bypass or resume the initialized processor
without recreating the session. The FP16 packing, inference, residual fusion,
and cleanup path described in [Video enhancement](enhancement.md) runs as one
stage in the ordered chain.

## Implementation

### Creation

`MediaOutputController.create` calls `MediaRenderer.create`, which initializes
`WebGpuVideoRenderer` and `WebAudioRenderer`. WebGPU initialization requests
the canvas, configures its context, and creates the presentation pipeline. Any
initialization failure prevents the provider session from opening.

### Stream and Track Attachment

`MediaRenderer` receives the backend `MediaStream` and later track
notifications. It routes video tracks to `WebGpuVideoRenderer`, where
`MediaStreamTrackProcessor` consumes decoded frames, and audio tracks to
`WebAudioRenderer`, which connects them to an `AudioContext`.

### Input Geometry

The controller exposes `inputGeometry(element)` from the renderer. This maps
pointer movement to the visible aspect-fitted canvas area and excludes
letterboxing.

### Close

The controller removes renderer listeners and calls `renderer.close()`. The
media renderer detaches tracks and closes both collaborators without removing
the application-owned canvas from the DOM.

## Collaborators

| Collaborator                | Interaction                                           |
| --------------------------- | ----------------------------------------------------- |
| Application output provider | Returns the application-owned canvas                  |
| Backend stream              | Supplies audio/video tracks                           |
| `MediaRenderer`             | Routes tracks and combines renderer lifecycle events  |
| Input controller            | Uses renderer geometry for pointer scaling            |
| `MediaSessionMedia`         | Forwards errors and audio state to application events |

## Invariants and Failure Handling

- Every media session uses the WebGPU canvas renderer.
- The provider result must be an unclaimed `HTMLCanvasElement`.
- WebGPU initialization failures prevent session creation.
- Audio playback never creates or mounts an HTML media element.
- Application-owned canvases remain mounted after SDK close.
- Fatal renderer errors propagate to the session and close it.

## Change Checklist

```powershell
yarn workspace @nictus/core typecheck
yarn build:console
```

Canvas behavior and GPU capability require browser validation by the user.

## Related Documents

- [WebGPU renderer](webgpu.md)
- [Web Audio renderer](audio.md)
- [Browser MediaSession](../sdk/session.md)
