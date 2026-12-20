# Web Audio Renderer

> `WebAudioRenderer` plays the inbound WebRTC audio track through the Web Audio API without creating an HTML media element.

## Read This When

Read this page before changing browser audio playback, autoplay handling, gain control, audio track replacement, or media renderer teardown.

## Responsibilities

- Create one low-latency `AudioContext` for the media renderer.
- Route the current inbound audio track through a `MediaStreamAudioSourceNode`.
- Use a `GainNode` to start and silence playback without rebuilding the graph.
- Resume audio from a user gesture and roll back state when the browser rejects it.
- Replace and disconnect audio tracks independently from video rendering.
- Close the audio graph and `AudioContext` during session shutdown.

## Source Map

| Item           | Path                                                    |
| -------------- | ------------------------------------------------------- |
| Audio renderer | `core/receiver/src/render/direct/renderer/audio.ts`     |
| Media renderer | `core/receiver/src/render/direct/renderer/index.ts`     |
| Public control | `core/receiver/src/media/session.ts`                    |
| Console toggle | `app/console/src/pages/Stream.tsx`                      |

## Design

### Direct Output Graph

The audio path is:

```text
inbound audio MediaStreamTrack
  -> MediaStreamAudioSourceNode
  -> GainNode
  -> AudioDestinationNode
```

`MediaRenderer` passes audio tracks directly to `WebAudioRenderer`. The audio
renderer creates a single-track `MediaStream` for `createMediaStreamSource` and
does not insert an `<audio>` element into the document.

### Low-Latency Context

The renderer constructs `AudioContext` with `latencyHint: "interactive"`. The
gain node starts at zero. Enabling playback resumes the context and sets gain
to one; disabling playback leaves the context alive with gain zero so a later
toggle does not need to rebuild the graph.

### Autoplay

Browsers may leave a newly constructed `AudioContext` suspended. Calling
`setAudioEnabled(true)` from a user gesture allows `resume()` to succeed. When
resume rejects, the renderer restores gain zero, marks audio disabled, emits
`audiostatechange`, and propagates the rejection to the caller.

An enable request that has no current audio track still prepares the context.
When a track arrives later, it is connected to the running graph without
waiting for another user action.

## Implementation

### Track Replacement

`attachTrack` disconnects the previous source and connects a new
`MediaStreamAudioSourceNode` for the supplied track. `detachTrack` disconnects
only the matching current track and silences the gain node. The requested
enabled state is retained so a replacement track resumes playback
automatically.

### Shutdown

`close` marks the renderer closed, invalidates pending resume work, disconnects
the source and gain nodes, and closes the `AudioContext`. The media renderer
closes audio and video as one operation while allowing either cleanup to run
even if the other fails.

## Collaborators

| Collaborator             | Interaction                                            |
| ------------------------ | ------------------------------------------------------ |
| `MediaRenderer`          | Routes audio tracks and forwards `audiostatechange`    |
| `MediaOutputController`  | Exposes enable state and forwards renderer events      |
| `MediaSessionMedia`      | Gives applications `setAudioEnabled` and state events  |
| WebRTC peer connection   | Supplies the inbound audio `MediaStreamTrack`          |

## Invariants and Failure Handling

- Audible playback only uses the Web Audio graph; no HTML media element is created.
- Rendering resources stay independent between audio and video.
- Disabling audio silences output without closing the context.
- Track removal clears gain so a stale source cannot remain audible.
- Rejected context resume restores the disabled state only for the current request.
- Teardown disconnects all nodes and closes the context.

## Change Checklist

```powershell
yarn workspace @nictus/core typecheck
yarn build:console
```

Audio device selection, autoplay policy, and audible output require validation
by the user in the target browser.

## Related Documents

- [Canvas output controller](controller.md)
- [WebGPU renderer](webgpu.md)
- [Browser MediaSession](../sdk/session.md)
