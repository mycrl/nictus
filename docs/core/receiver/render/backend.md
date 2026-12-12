# Browser Render Backend Selection

> `MediaOutputController` selects one presentation strategy during session creation and owns its lifecycle without taking DOM ownership away from the application.

## Read This When

Read this page before changing backend selection, output-provider behavior, frame processor rules, audio control, or renderer cleanup.

## Responsibilities

- Accept an application-owned output provider.
- Select and construct WebGPU or native video.
- Enforce backend-specific frame processor rules.
- Attach inbound media streams and tracks.
- Forward output errors and audio state.
- Release SDK bindings while leaving the DOM element mounted.

## Source Map

| Item                                 | Path                                                                             |
| ------------------------------------ | -------------------------------------------------------------------------------- |
| Output controller and provider types | `core/receiver/src/render/controller.ts`, `core/receiver/src/render/provider.ts` |
| WebGPU renderer                      | `core/receiver/src/render/direct/`                                               |
| Video fallback                       | `core/receiver/src/render/video.ts`                                              |
| Session integration                  | `core/receiver/src/media/session.ts`                                             |

## Design

### Provider Ownership

The application supplies the element through:

```ts
type VideoOutputProvider = (
  kind: "webgpu" | "video",
) => HTMLCanvasElement | HTMLVideoElement | Promise<...>;
```

The SDK validates the element type and binds media behavior. The application owns mounting, CSS layout, and removal.

### Backend Rules

| Requested backend | Behavior                                                |
| ----------------- | ------------------------------------------------------- |
| `auto`            | Try WebGPU, fall back only for `WebGpuUnavailableError` |
| `webgpu`          | Require canvas and WebGPU; no fallback                  |
| `video`           | Require native video; reject frame processors           |

Application contract errors such as returning the wrong element type are not capability failures and do not fall back.

### Frame Processor Scope

`FrameTextureProcessor` receives:

- The SDK `GPUDevice` once through `initialize`.
- The copied source `GPUTexture` for each frame.
- The SDK command encoder when available.

It returns a presentation texture owned by the processor. The SDK borrows that texture for the current submission and calls `dispose()` at session shutdown.

## Implementation

### Creation

`MediaOutputController.create`:

1. For `video`, rejects a frame processor, requests a video element, and creates `VideoOutputRenderer`.
2. For `webgpu`, creates `WebGpuVideoRenderer`.
3. For `auto`, attempts WebGPU.
4. On `WebGpuUnavailableError`, requests a video element and creates fallback.
5. On other errors, fails session creation.

### Stream and Track Attachment

The selected renderer receives the backend `MediaStream` and later track notifications. Each renderer decides how to consume video and audio tracks.

### Audio

Audio enablement is delegated to the renderer. Both backends expose the same `setAudioEnabled` behavior, but WebGPU uses a hidden audio element while native video uses the supplied `<video>` element.

### Input Geometry

The render controller exposes `inputGeometry(element)` from the selected renderer. This maps pointer movement to visible video content, excluding letterboxing.

### Close

The controller removes renderer event listeners and calls the backend-specific `close`. It does not remove the application's canvas or video element from the DOM.

## Collaborators

| Collaborator                | Interaction                                           |
| --------------------------- | ----------------------------------------------------- |
| Application output provider | Returns the requested element                         |
| Backend stream              | Supplies audio/video tracks                           |
| Input controller            | Uses renderer geometry for pointer scaling            |
| `MediaSessionMedia`         | Forwards errors and audio state to application events |

## Invariants and Failure Handling

- At most one output backend is active per session.
- The SDK requests only the selected element kind.
- `auto` silently falls back only when WebGPU is unavailable.
- Explicit `webgpu` and `video` never fall through.
- Frame processors are WebGPU-only.
- Application-owned DOM elements remain mounted after SDK close.
- Fatal renderer errors propagate to the session and close it.

## Change Checklist

```powershell
yarn workspace @nictus/core typecheck
yarn build:console
```

Canvas/video behavior and GPU capability require browser validation by the user.

## Related Documents

- [WebGPU renderer](webgpu.md)
- [Video fallback](video.md)
- [Browser MediaSession](../sdk/session.md)
