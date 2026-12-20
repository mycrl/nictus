# Canvas Output Controller

> `MediaOutputController` owns one WebGPU presentation lifecycle over an application-provided canvas without taking DOM ownership away from the application.

## Read This When

Read this page before changing the output-provider contract, frame processor integration, canvas validation, audio control, or renderer cleanup.

## Responsibilities

- Accept an application-owned canvas provider.
- Create the WebGPU renderer before opening the media session.
- Validate the provider result and configure the canvas for WebGPU.
- Attach inbound media streams and tracks.
- Forward renderer errors and audio state.
- Release SDK bindings while leaving the canvas mounted.

## Source Map

| Item                                 | Path                                                                             |
| ------------------------------------ | -------------------------------------------------------------------------------- |
| Output controller and provider types | `core/receiver/src/render/controller.ts`, `core/receiver/src/render/provider.ts` |
| WebGPU renderer                      | `core/receiver/src/render/direct/`                                               |
| Session integration                  | `core/receiver/src/media/session.ts`                                             |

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

## Implementation

### Creation

`MediaOutputController.create` probes WebGPU, creates
`WebGpuVideoRenderer`, requests the canvas, configures its context, and creates
the presentation pipeline. Any failure prevents the provider session from
opening.

### Stream and Track Attachment

The renderer receives the backend `MediaStream` and later track notifications.
Video tracks feed `MediaStreamTrackProcessor`; audio tracks feed the hidden
audio element owned by the renderer.

### Input Geometry

The controller exposes `inputGeometry(element)` from the renderer. This maps
pointer movement to the visible aspect-fitted canvas area and excludes
letterboxing.

### Close

The controller removes renderer listeners and calls `renderer.close()`. It does
not remove the application-owned canvas from the DOM.

## Collaborators

| Collaborator                | Interaction                                           |
| --------------------------- | ----------------------------------------------------- |
| Application output provider | Returns the application-owned canvas                  |
| Backend stream              | Supplies audio/video tracks                           |
| Input controller            | Uses renderer geometry for pointer scaling            |
| `MediaSessionMedia`         | Forwards errors and audio state to application events |

## Invariants and Failure Handling

- Every media session uses the WebGPU canvas renderer.
- The provider result must be an unclaimed `HTMLCanvasElement`.
- WebGPU initialization failures prevent session creation.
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
- [Browser MediaSession](../sdk/session.md)
