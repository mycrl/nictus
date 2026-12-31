# Browser Receiver Overview

> `core/receiver` is the transport-neutral browser SDK that turns application-provided signaling and output elements into a managed WebRTC session with rendering, input, statistics, and adaptive jitter buffering.

## Read This When

Read this page before changing package exports, layer boundaries, application ownership, or the responsibilities of the browser SDK.

## Responsibilities

The package provides:

- A public `Nictus` session registry.
- `MediaSessionConfig` and `MediaSession`.
- An RTC session that consumes an application-owned signaling stream.
- Peer connection and signaling ownership.
- Browser input capture and host-cursor-driven pointer behavior.
- WebGPU presentation into an application-owned canvas.
- Real RTC statistics and adaptive jitter-buffer control.
- Package-wide filtered diagnostic logging.

## Source Map

| Area                | Path                                                                          |
| ------------------- | ----------------------------------------------------------------------------- |
| Public package root | `core/receiver/src/index.ts`                                                  |
| Typed events        | `core/receiver/src/events.ts`                                                 |
| Diagnostic logger   | `core/receiver/src/logging.ts`                                                |
| Public session facade | `core/receiver/src/session/session.ts`                                      |
| Session configuration | `core/receiver/src/session/config.ts`                                      |
| Public type boundary | `core/receiver/src/session/index.ts`                                        |
| RTC session         | `core/receiver/src/rtc/session.ts`                                            |
| Peer and signaling  | `core/receiver/src/rtc/peer.ts`, `core/receiver/src/rtc/signaling.ts`         |
| Input               | `core/receiver/src/input/`                                                    |
| Output              | `core/receiver/src/output/`                                                   |
| RTC statistics      | `core/receiver/src/rtc/stats.ts`                                              |
| Stats subscriptions | `core/receiver/src/session/stats.ts`                                          |
| Adaptive jitter     | `core/receiver/src/rtc/jitter/`                                               |

## Design

### Application-Owned Integration

The integrating application owns:

- Remote session discovery and authentication.
- Physical signaling transport.
- The canvas element and its DOM mounting.
- User interaction that starts input or audio.
- Business state and persistence.

The SDK owns:

- WebRTC peer creation and signaling ordering.
- Media-stream attachment.
- Input DOM capture while enabled.
- WebGPU canvas presentation lifecycle.
- Statistics sampling and jitter-buffer adjustment.
- Session shutdown.

### Directory Namespaces

Public domains use semantic directories and `index.ts` boundaries. The main public entry is `src/index.ts`; package subpaths expose session and input domains.

### Session Stack

```text
Nictus
  -> MediaSession
    -> MediaSessionMedia
      -> InputSession
      -> MediaOutput
      -> StatsSampler
    -> WebRtcSession
      -> PeerConnectionController
      -> SignalChannel
      -> StreamStatsReader
      -> AdaptiveJitterBufferController
```

## Implementation

`Nictus.createMediaSession` creates a `MediaSession` and tracks it by `session.id`. Closing a session removes it from the registry.

`MediaSession.open` creates the WebGPU canvas output first, then asks the
application `MediaSessionProvider` to open the session and return a signaling
output stream. If output creation fails, no WebRTC session is opened. If
provider opening fails, the output is closed.

`MediaSessionMedia` is the public media handle over the input, output, and
statistics services. It wires output geometry into input capture but leaves
DOM input behavior to `input` and presentation behavior to `output`.

`WebRtcSession` wires signaling to the browser peer. It provides raw tracks,
input-channel bytes, and normalized RTC statistics. It does not decode input
protocol messages or know how media is presented.

`input` owns browser capture, input and cursor protocols, Pointer Lock,
Keyboard Lock, and release of local state. `output` owns track routing, WebGPU
video, enhancement, Web Audio, and presentation side effects. RTC and both
feature modules remain independent of the session facade.

All receiver diagnostics pass through the shared logger. Applications select
the package-wide level through `Logger.setLevel`; see [Logging](CoreReceiverLogging.md).

## Collaborators

| Collaborator                    | Contract                                                                                      |
| ------------------------------- | --------------------------------------------------------------------------------------------- |
| Integrating application         | Binds routing and supplies session metadata and signaling streams                            |
| Application output provider     | Returns the application-owned canvas configured by the SDK                                    |
| Application signaling callbacks | Observe local offer/answer/candidate messages when a provider also supports callback delivery |
| Remote peer                     | Sends media and receives input over WebRTC                                                    |

## Invariants and Failure Handling

- The SDK does not implement application discovery or authentication.
- The SDK does not receive or interpret application routing or business request fields.
- The SDK does not create DOM output implicitly; the application provider supplies it.
- `FrameTextureProcessor` runs in the WebGPU canvas presentation pipeline.
- A provider-owned session is closed when its signaling stream ends unexpectedly.
- Fatal render errors pass through signaling callbacks, emit a session error, and close the session.
- Statistics are derived from real RTC data.
- Receiver modules do not write directly to the console or log high-frequency
  media/input traffic.
- Close operations are idempotent.

## Change Checklist

```powershell
yarn workspace @nictus/core typecheck
yarn build:console
```

Browser, GPU, codec, pointer-lock, and media-device behavior require user validation.

## Related Documents

- [SDK index](CoreReceiverSdkIndex.md)
- [Logging](CoreReceiverLogging.md)
- [System overview](ArchitectureSystem.md)
- [End-to-end flows](ArchitectureFlows.md)
