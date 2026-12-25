# Browser Nictus and MediaSession

> `Nictus` owns a registry of browser sessions, while `MediaSession` combines application output, signaling, media presentation, input, and statistics into one lifecycle.

## Read This When

Read this page before changing the public browser API, configuration fields, output-provider contract, session events, input attachment, or shutdown.

## Responsibilities

### `Nictus`

- Track sessions created with an application-supplied `MediaSessionProvider`.
- Create sessions without starting negotiation.
- Track active sessions by session ID.
- Close one or all sessions.
- Leave provider ownership with the application.

The application binds discovery, routing, and target selection inside each
provider. The receiver passes only the signaling input stream to
`provider.createSession`.

### `MediaSession`

- Open a provider-backed backend.
- Own `MediaSessionBackend`.
- Expose immutable `session` metadata and a `media` facade.
- Forward backend state and close events.
- Release signaling and peer resources without waiting for renderer cleanup.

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
() => HTMLCanvasElement | Promise<HTMLCanvasElement>;
```

The SDK probes WebGPU before calling the provider, then configures the returned
canvas for presentation. The application mounts and removes the canvas.

### Input Independence

`MediaSessionConfig.inputElement` is independent of the render output. An application may attach input to a wrapper or another layout element. Pointer coordinates are still scaled against the visible video content.

### Media Facade

`MediaSessionMedia` owns:

- Render output controller.
- Connection input controller.
- Statistics sampler.
- Track subscription.

It republishes `controlchange`, `hostcursorchange`, `pointercapturechange`,
`audiostatechange`, `enhancementstatechange`, and fatal `error` events.

## Implementation

### Session Creation

`Nictus.createMediaSession`:

1. Rejects use after `Nictus.close()`.
2. Calls `MediaSession.open` with the caller-supplied provider.
3. Closes the new session if the registry closed during creation.
4. Stores the session by ID.
5. Removes it when the session emits `close`.

`MediaSession.open`:

1. Creates `MediaOutputController` from the provider, optional synchronous frame
   processor, or an ordered asynchronous processor list.
2. Opens `MediaSessionBackend` and lets the application provider create the
   signaling session.
3. Closes output controller if backend creation fails.
4. Constructs the media facade and event forwarding.

### Media Behavior

`MediaSessionMedia.isActive` is true only when the backend is open and the peer state is `connected`.

`attachInput` attaches an element and supplies a default geometry resolver from the visible video area when the caller does not override it.

`subscribeStats` delegates to one shared `StatsSampler` used by all listeners.

`setVideoEnhancementEnabled` controls the local asynchronous processor chain
without signaling the sender. The first enable initializes every processor in
order. Later enables reuse them. Disable bypasses the chain and prevents an
in-flight result from being presented.

### Events

`MediaSession` emits:

- `statechange` with normalized connection state.
- `error` with a fatal media output error.
- `close` after resources are released.

A media error is forwarded to `MediaSessionSignaling.onError`, emitted to application listeners, and followed by session close.

SDK events retain the native `EventTarget` interface. Code inside the receiver
uses `on` and disposable subscriptions instead of handler fields:

```ts
const listeners = session.media.on({
    controlchange: (enabled) => {
        console.log(enabled);
    },
    audiostatechange: (enabled) => {
        console.log(enabled);
    },
});

listeners.controlchange.dispose();
```

See [Event subscriptions](events.md) for object-form registrations, target
inheritance/composition, and direct subscription ownership.

### Diagnostics

Applications control receiver console output through `Logger.setLevel` and
read `Logger.level`. The default is `info`; use `debug` for detailed
negotiation, track, rendering, input, and jitter diagnostics. The setting
applies to every session in the loaded receiver module. See
[Logging](../logging.md).

### Close

```text
dispose backend/session subscriptions
  -> start backend close
    -> start signaling cancellation
    -> close peer and input channel immediately
    -> stop jitter controller
  -> start media close in parallel
    -> dispose input/output subscriptions and stop stats
    -> close input
    -> close renderer asynchronously
  -> wait for both paths
  -> emit close
```

Both paths start synchronously before `close()` returns its promise. Slow
WebGPU, audio, or application frame-processor cleanup therefore cannot retain
the old `RTCPeerConnection`. Repeated calls return the same completion promise.
After backend cleanup starts, callers may immediately create a new session
without waiting for unrelated rendering resources.

## Collaborators

| Collaborator          | Interaction                                     |
| --------------------- | ----------------------------------------------- |
| Application provider  | Supplies session metadata and signal streams    |
| `MediaSessionBackend` | Owns peer, signaling, stats, and jitter         |
| Render controller     | Owns WebGPU presentation on the provided canvas |
| Input controller      | Captures and encodes browser events             |
| Stats sampler         | Shares periodic RTC sampling across consumers   |

## Invariants and Failure Handling

- `MediaSessionConfig.output` is mandatory.
- WebGPU initialization failures prevent session creation.
- `FrameTextureProcessor` runs in the WebGPU presentation pipeline.
- Synchronous and asynchronous frame processors cannot be configured together.
- Asynchronous processors run strictly in configured order, with each output
  becoming the next input.
- Optional enhancement failures fall back to original frames and do not close
  the session.
- `VideoEnhancer` uses a built-in single-pass WGSL port of AMD FidelityFX RCAS
  for adaptive sharpening, followed by an optional Nictus color adjustment. It
  needs neither model assets nor a network request beyond loading the shader
  shipped with the receiver.
- The SDK never mounts the output element; the application owns DOM lifecycle.
- Session start is explicit and only begins negotiation.
- Fatal renderer errors close the whole session.
- A `failed` or `closed` peer starts the same session cleanup automatically.
- Session and Nictus close methods are idempotent, and repeated calls share the
  in-flight completion promise.

## Change Checklist

```powershell
yarn workspace @nictus/core typecheck
yarn build:console
```

Pointer Lock, audio autoplay, WebGPU, and codec behavior require browser validation by the user.

## Related Documents

- [Session backend](session-backend.md)
- [Event subscriptions](events.md)
- [Logging](../logging.md)
- [Peer and signaling](../session/peer-signaling.md)
- [Canvas output controller](../render/controller.md)
