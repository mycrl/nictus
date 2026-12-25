# Browser Session Backend

> `MediaSessionBackend` joins the application's signaling stream to the browser peer, statistics reader, and adaptive jitter controller.

## Read This When

Read this page before changing provider/session stream wiring, local signaling, backend state, input channel readiness, or backend shutdown.

## Responsibilities

- Open an application provider session.
- Retain the session metadata returned by the provider.
- Create peer, signaling, stats, and jitter collaborators.
- Start the browser as offerer when requested.
- Expose media stream, connection state, input readiness, and statistics without leaking low-level objects.
- Close collaborators in a safe order.

## Source Map

| Item              | Path                                     |
| ----------------- | ---------------------------------------- |
| Backend           | `core/receiver/src/session/backend.ts`   |
| Provider types    | `core/receiver/src/session/index.ts`     |
| Signaling channel | `core/receiver/src/session/signaling.ts` |
| Peer controller   | `core/receiver/src/session/peer.ts`      |
| Stats reader      | `core/receiver/src/session/stats.ts`     |
| Adaptive jitter   | `core/receiver/src/jitter/controller.ts` |

## Design

### Provider Contract

The application provider receives only a readable signal stream. Discovery,
routing, and session creation are already owned and bound by the application.
The provider returns:

- `session: SessionInfo`.
- `output: ReadableStream<Signal>` for remote messages.
- The writable side is kept inside the SDK through `TransformStream`.

This keeps physical transport out of `@nictus/core`.

### One Shared Stats Path

The backend constructs one `StreamStatsReader`. Application stats subscriptions and adaptive jitter both use the same reader, which coalesces concurrent `getStats()` work.

### Optional Signaled Callbacks

Every local signal is written to the session stream. When the provider also installs `sessionSignaling.onSignal`, the same local offer, answer, or candidate is reported through that callback.

## Implementation

### Open

```text
TransformStream<Signal>
  -> provider.createSession(readable)
  -> new MediaSessionBackend(
       session,
       writable writer,
       remote signal reader,
       config,
       signaling
     )
```

If the provider throws, the writable side is aborted and the error propagates.

### Construction

The backend creates:

1. `AdaptiveJitterBufferController`.
2. `PeerConnectionController`, using session ICE servers and configuration.
3. `StreamStatsReader`.
4. `SignalChannel`, with provider stream halves and peer operations.
5. Connection-state subscription and application state callback.

### Start

`start()` starts remote signal consumption and creates the browser offer. Repeated starts return without a second negotiation. Startup failure closes the backend before returning the error.

### Remote Signals

`onSignal()` forwards manually delivered application signals to `SignalChannel`.

### Closing

`close()`:

1. Marks the backend closed.
2. Removes the peer-state subscription.
3. Starts cancelling signaling streams and candidate forwarding without
   waiting for stream promises.
4. Immediately closes the peer and input channel.
5. Stops adaptive jitter sampling.
6. Stores the signaling shutdown promise and emits `close`.

Repeated calls return the same promise. A peer transition to `failed` or
`closed` invokes the same close path because neither state is recoverable
without a later negotiation.

## Collaborators

| Collaborator               | Interaction                                                    |
| -------------------------- | -------------------------------------------------------------- |
| `MediaSession`             | Owns backend and maps close/state events                       |
| Application provider       | Owns discovery, session request, and physical signal transport |
| `SignalChannel`            | Orders SDP/ICE and watches stream completion                   |
| `PeerConnectionController` | Owns browser peer, tracks, data channel, and RTC stats         |
| `StreamStatsReader`        | Normalizes stats and feeds jitter policy                       |

## Invariants and Failure Handling

- Session metadata is immutable after provider return.
- ICE servers always come from the provider session; application RTC options cannot replace them.
- A remote signaling stream ending unexpectedly closes the local session.
- A terminal peer state (`failed` or `closed`) closes the local session.
- `getStats()` on a closed backend returns `undefined`.
- Input send returns `false` when the backend is closed or channel is not open.
- Backend close is idempotent and its repeated calls await the same completion.

## Change Checklist

```powershell
yarn workspace @nictus/core typecheck
yarn build:console
```

Validate signaling reconnect and provider behavior in the integrating application.

## Related Documents

- [Nictus and MediaSession](session.md)
- [Peer and signaling](../session/peer-signaling.md)
- [Statistics](../session/stats.md)
- [Adaptive jitter](../jitter/jitter.md)
