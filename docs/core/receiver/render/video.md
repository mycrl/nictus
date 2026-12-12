# Native Video Fallback

> `VideoOutputRenderer` binds the inbound media stream directly to an application-owned `<video>` element and relies on the browser's native media presentation and power management.

## Read This When

Read this page before changing fallback autoplay, audio behavior, stream binding, input geometry, or video teardown.

## Responsibilities

- Bind the incoming `MediaStream` to the provided video element.
- Set autoplay and inline playback.
- Start muted and expose explicit audio enablement.
- Compute visible content geometry for input scaling.
- Clear SDK bindings when the session closes.

## Source Map

| Item                    | Path                                     |
| ----------------------- | ---------------------------------------- |
| Video renderer          | `core/receiver/src/render/video.ts`      |
| Content geometry helper | `core/receiver/src/input/dom.ts`         |
| Backend selector        | `core/receiver/src/render/controller.ts` |

## Design

The fallback does not use `MediaStreamTrackProcessor`, WebGPU, or frame processors. The video element consumes the stream directly.

The renderer sets:

```text
autoplay = true
playsInline = true
muted = true
```

Applications should still style the element for visible layout and object fitting.

## Implementation

### Attach

`attachStream`:

1. Detaches any previous stream listener.
2. Stores the new stream.
3. Adds an `addtrack` listener.
4. Assigns `video.srcObject`.
5. Calls `play()`.

`attachTrack` is a no-op because the browser video element already owns the stream.

### Audio

`setAudioEnabled(false)` mutes the element.

`setAudioEnabled(true)` unmutes and calls `play().catch`. On autoplay rejection, audio state is reset to disabled and muted before the error is rethrown.

### Input Geometry

`contentArea(video)` computes the visible video rectangle after `object-fit` style letterboxing. Scale values convert CSS-space movement to source video pixels.

### Close

Close removes the stream listener, pauses playback, and clears `srcObject`. It does not remove the application-owned element.

## Collaborators

| Collaborator         | Interaction                          |
| -------------------- | ------------------------------------ |
| Backend media stream | Supplies direct audio/video playback |
| Input controller     | Uses content rectangle and scale     |
| `MediaSessionMedia`  | Exposes audio state and errors       |

## Invariants and Failure Handling

- No hidden canvas or WebGPU device is created.
- Audio starts muted.
- Autoplay failure is recovered by reverting to muted state.
- The application owns element mounting and removal.
- Closing the session clears video binding but leaves the element available.
- Frame processors are rejected before this renderer is created.

## Change Checklist

```powershell
yarn workspace @nictus/core typecheck
yarn build:console
```

Autoplay, audio, CSS object-fit, and fullscreen behavior require browser validation.

## Related Documents

- [Backend selection](backend.md)
- [WebGPU renderer](webgpu.md)
- [Browser input](../input/input.md)
