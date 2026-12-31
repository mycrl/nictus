# Browser Receiver Logging

> The receiver centralizes console output behind one package-wide logger with externally selectable severity levels and structured lifecycle diagnostics.

## Read This When

Read this page before adding diagnostics to a receiver module, changing the
public logging API, or investigating noisy or missing browser console output.

## Responsibilities

- Route every receiver diagnostic through one logger.
- Filter messages by `silent`, `error`, `warn`, `info`, or `debug`.
- Prefix messages with a stable module scope.
- Expose level control through the public package entry.
- Record meaningful lifecycle transitions and failures.
- Avoid logging per-frame work, input traffic, ICE candidates, or periodic
  statistics samples.

## Source Map

| Item                   | Path                                                                |
| ---------------------- | ------------------------------------------------------------------- |
| Logger and public API  | `core/receiver/src/logging.ts`                                      |
| Public package exports | `core/receiver/src/index.ts`                                        |
| Session lifecycle      | `core/receiver/src/session/session.ts`                            |
| Backend and signaling  | `core/receiver/src/session/`                                        |
| Rendering and GPU      | `core/receiver/src/render/`                                         |
| Input and host cursor  | `core/receiver/src/input/`                                         |
| Adaptive jitter buffer | `core/receiver/src/rtc/jitter/controller.ts`                        |

## Design

### Public Control

Applications control one module-wide level:

```ts
import { Logger } from "@nictus/core";

const previous = Logger.level;
Logger.setLevel("debug");

// Restore the application's preferred level later.
Logger.setLevel(previous);
```

The default is `info`. Severity is cumulative:

| Level    | Emitted messages                          |
| -------- | ----------------------------------------- |
| `silent` | None                                      |
| `error`  | Fatal or operation-blocking failures      |
| `warn`   | Recoverable failures and feature fallback |
| `info`   | Lifecycle and state transitions           |
| `debug`  | Diagnostic details behind `info`          |

The setting is owned by the loaded `@nictus/core` module and therefore applies
to every receiver session created by that module instance. It does not alter
Application, browser, or unrelated host logging.

### Log Policy

Messages include a stable scope such as `[Nictus receiver:peer]` and structured
details as a second console argument. Important information stays at `info`:

- Session creation, negotiation start, and shutdown.
- Provider session opening and readiness.
- Offer/answer exchange stages and WebRTC connection state.
- Remote track receipt and decoded video texture size changes.
- WebGPU adapter selection and renderer readiness.
- Video enhancement state changes and shader pipeline readiness.
- Audio playback state changes.
- Remote input enablement, input-channel closure, and adaptive jitter target
  changes.

`debug` holds detailed diagnostics such as the adapter description, canvas
backing-size changes, pointer capture transitions, host cursor visibility, and
amplifier resource cleanup. Failures use `warn` when playback can continue and
`error` when an operation cannot complete.

The following paths intentionally produce no per-event log:

- Decoded video frames and GPU submissions.
- Mouse movement, button, wheel, and keyboard messages.
- Host cursor heartbeat synchronization.
- Individual ICE candidates and candidate-pair statistics.
- Periodic RTC statistics samples.

Optional capability warnings such as unsupported Keyboard Lock, unsupported
screen Wake Lock, and an unsupported jitter-buffer receiver are emitted at most
once per controller. A repeated ICE candidate write failure is also reported
once so a broken signaling channel cannot flood the console.

No log contains SDP, TURN credentials, input payloads, or frame contents.

## Implementation

The exported `Logger` class owns the current static level and maps the five
public severities to the matching `console` method. Receiver modules and
applications use the same `Logger` API, and the `LogLevel` type is exported
from the package root.

Level checks happen before the message prefix or details object is written.
The logger has no browser-service, network, storage, or application dependency
and can be used before a WebGPU device, peer connection, or session exists.

## Collaborators

| Collaborator             | Interaction                                    |
| ------------------------ | ---------------------------------------------- |
| Browser console          | Receives filtered, scoped diagnostic calls     |
| Receiver modules         | Submit scoped messages and structured details  |
| Application integration  | Selects and restores the receiver log level    |
| Session and media layers | Emit lifecycle, state, and failure information |

## Invariants and Failure Handling

- Receiver modules do not call `console` directly.
- `silent` suppresses every receiver message, including errors.
- The default level is `info`.
- Logging a failure never throws into media, input, or rendering flow.
- High-frequency media, input, signaling-candidate, and stats paths do not log
  per event.
- Credentials, SDP, frame data, and input payloads are never written.
- Optional-capability warnings are rate-limited by state rather than emitted
  on every request.

## Change Checklist

```powershell
yarn workspace @nictus/core typecheck
yarn build:console
```

Check the browser console in each target browser because its default console
filter can hide `debug` output.

## Related Documents

- [Receiver overview](CoreReceiverOverview.md)
- [Nictus and MediaSession](CoreReceiverSdkSession.md)
- [WebGPU renderer](CoreReceiverRenderWebgpu.md)
- [Input](CoreReceiverInput.md)
