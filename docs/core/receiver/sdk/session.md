# Browser Nictus and MediaSession

> `Nictus` owns a registry of browser sessions, while `MediaSession` combines application output, signaling, media presentation, input, and statistics into one lifecycle.

## Read This When

Read this page before changing the public browser API, configuration fields, output-provider contract, session events, input attachment, or shutdown.

## Responsibilities

### `Nictus`

- Accept one `MediaSessionProvider`.
- Create sessions without starting negotiation.
- Track active sessions by session ID.
- Close one or all sessions.
- Leave provider ownership with the application.

### `MediaSession`

- Open a provider-backed backend.
- Own `MediaSessionBackend`.
- Expose immutable `session` metadata and a `media` facade.
- Forward backend state and close events.
- Close media before signaling and peer resources.

## Source Map

| Item                             | Path                                   |
| -------------------------------- | -------------------------------------- |
| Package entry and Nictus         | `core/receiver/src/index.ts`           |
| Configuration and session facade | `core/receiver/src/media/session.ts`   |
| Session types                    | `core/receiver/src/session/index.ts`   |
| Backend                          | `core/receiver/src/session/backend.ts` |

## Design

### Output Provider

`MediaSessionConfig.output` is an asynchronous application-owned provider:

```ts
(kind: "webgpu" | "video") => HTMLCanvasElement | HTMLVideoElement;
```

The SDK requests only the backend it has selected. The application mounts and removes the returned element.

`renderBackend` values:

- `auto`: probe WebGPU, then request a video element only if WebGPU is unavailable.
- `webgpu`: force canvas presentation.
- `video`: force native video playback.

### Input Independence

`MediaSessionConfig.inputElement` is independent of the render output. An application may attach input to a wrapper or another layout element. Pointer coordinates are still scaled against the visible video content.

### Media Facade

`MediaSessionMedia` owns:

- Render output controller.
- Connection input controller.
- Statistics sampler.
- Track subscription.

It republishes `controlchange`, `hostcursorchange`, `pointercapturechange`, `audiostatechange`, and fatal `error` events.

## Implementation

### Session Creation

`Nictus.createMediaSession`:

1. Rejects use after `Nictus.close()`.
2. Calls `MediaSession.open`.
3. Closes the new session if the registry closed during creation.
4. Stores the session by ID.
5. Removes it when the session emits `close`.

`MediaSession.open`:

1. Creates `MediaOutputController` from the provider and selected backend.
2. Opens `MediaSessionBackend`.
3. Closes output controller if backend creation fails.
4. Constructs the media facade and event forwarding.

### Media Behavior

`MediaSessionMedia.isActive` is true only when the backend is open and the peer state is `connected`.

`attachInput` attaches an element and supplies a default geometry resolver from the visible video area when the caller does not override it.

`subscribeStats` delegates to one shared `StatsSampler` used by all listeners.

### Events

`MediaSession` emits:

- `statechange` with normalized connection state.
- `error` with a fatal media output error.
- `close` after resources are released.

A media error is forwarded to `MediaSessionSignaling.onError`, emitted to application listeners, and followed by session close.

### Close

```text
remove backend/session listeners
  -> close media facade
    -> remove input/output/stats listeners
    -> close input and renderer
  -> close backend
    -> close signaling
    -> close peer
    -> stop jitter controller
  -> emit close
```

## Collaborators

| Collaborator          | Interaction                                   |
| --------------------- | --------------------------------------------- |
| Application provider  | Supplies session metadata and signal streams  |
| `MediaSessionBackend` | Owns peer, signaling, stats, and jitter       |
| Render controller     | Selects and owns WebGPU or video output       |
| Input controller      | Captures and encodes browser events           |
| Stats sampler         | Shares periodic RTC sampling across consumers |

## Invariants and Failure Handling

- `MediaSessionConfig.output` is mandatory.
- Explicit `video` mode rejects a frame processor.
- `auto` fallback happens only for `WebGpuUnavailableError`.
- The SDK never mounts the output element; the application owns DOM lifecycle.
- Session start is explicit and only begins negotiation.
- Fatal renderer errors close the whole session.
- Session and Nictus close methods are idempotent.

## Change Checklist

```powershell
yarn workspace @nictus/core typecheck
yarn build:console
```

Pointer Lock, audio autoplay, WebGPU, and codec behavior require browser validation by the user.

## Related Documents

- [Session backend](session-backend.md)
- [Peer and signaling](../session/peer-signaling.md)
- [Render backends](../render/backend.md)
