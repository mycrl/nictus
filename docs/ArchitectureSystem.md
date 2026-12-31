# System Overview

> Nictus separates discovery and session coordination from peer-to-peer media, then carries keyboard and mouse input back to the Agent over a reverse WebRTC data channel.

## Read This When

Read this page to understand module boundaries, decide whether a change belongs in `core`, `gateway`, or a reference application, or identify which layer owns networking and media.

## Responsibilities

Nictus has four cooperating planes:

| Plane     | Main components                                            | Responsibility                                                  |
| --------- | ---------------------------------------------------------- | --------------------------------------------------------------- |
| Control   | Agent, Broker, Console                                     | Agent/game discovery, session creation, occupancy, and presence |
| Signaling | Gateway, protorpc, WebSocket                               | SDP and ICE forwarding; it does not carry WebRTC media          |
| Media     | `core/sender`, browser WebRTC, `core/receiver`             | Capture, conversion, encoding, RTP, decoding, and presentation  |
| Input     | Browser input controller, `input` data channel, USB/IP HID | Console-to-Agent keyboard and mouse delivery                    |

## Source Map

| Area                  | Path                                                                                  |
| --------------------- | ------------------------------------------------------------------------------------- |
| Native SDK root       | `core/sender/src/lib.rs`                                                              |
| Native media session  | `core/sender/src/session/mod.rs`                                                      |
| Capture session       | `core/sender/src/session/capture.rs`                                                  |
| Browser SDK           | `core/receiver/src/index.ts`                                                          |
| Browser media session | `core/receiver/src/session/session.ts`                                                |
| Gateway protocol      | `gateway/src/lib.rs`                                                                  |
| Agent application     | `app/agent/src/main.rs`, `app/agent/src/configure.rs`, `app/agent/src/service/`       |
| Broker application    | `app/broker/src/transport.rs`                                                         |
| Console application   | `app/console/src/services/gateway.ts`                                                 |
| Trainer application   | `app/trainer/src/video.rs`, `app/trainer/src/train.rs`, `app/trainer/src/validate.rs` |

## Design

### SDK First

The reusable implementation lives in `core/sender` and `core/receiver`. The reference applications compose those SDKs:

- `app/agent` loads a JSON configuration file, registers monitor and launchable
  game sources, reconnects, and delegates monitor sessions to Core.
- `app/broker` maintains online Agents, target-session occupancy, ICE
  configuration, and signaling bridges.
- `app/console` owns the Agent-node/desktop-and-game-card UI, input attachment,
  application output elements, and real statistics presentation.
- `app/trainer` owns in-memory video round trips, checkpoint training, and the
  WebGPU comparison window while `crates/trainer` remains codec-agnostic.

### Media Bypasses the Broker

The Broker does not forward video or audio. It supplies the same ICE servers and immutable session metadata to both peers; the Agent and browser then establish a peer-to-peer WebRTC connection.

### Shared Graphics Device

One `Nictus` instance owns one `Arc<Graphics>`. Desktop capture, GPU conversion, and hardware encoding must use that same D3D11 device. Cross-device sharing of raw textures is intentionally unsupported.

### Transport-Neutral Core Types

`core::session` defines its own `Signal`, `MediaSessionConfig`, and
`VideoStreamConfig`, while frames and textures live in `core::media`. Core does
not depend on Gateway or protorpc. Applications adapt Gateway values into core
values and back.

## Implementation

The Agent registers configured monitor and game Sources through one Gateway
WebSocket. Each Source declares its own supported codecs, resolutions, frame
rates, and bitrates. A monitor session captures the selected display through an
Agent-owned Core runtime without launching a process. A game session launches
the selected executable, correlates its named-pipe bridge by PID, and keeps
capture and media inside the game process. The named pipe carries only startup
configuration and WebRTC signaling. The Console selects one monitor or game card
and requests a session with its advertised settings.

The Browser receiver normally acts as the WebRTC offerer. Its offer reaches the Agent through the Broker signaling bridge. `CaptureMediaSession::on_signal` applies the remote description, generates an answer, sets the local description, and emits the answer and local ICE candidates through the application's `MediaSessionSignaling` implementation.

The native media path uses Windows Graphics Capture, a reusable NV12 texture
pool, D3D11 Video Processor format conversion, a WebRTC video adapter, and an
injected FFmpeg encoder factory. The browser consumes the decoded track through
`MediaStreamTrackProcessor` and presents it with WebGPU on an application-provided
canvas.

System audio is captured from the Windows output loopback, resampled by FFmpeg, chunked as interleaved S16 PCM, and submitted to the WebRTC audio track.

The browser creates a data channel labeled `input`. The Agent accepts only that channel, decodes MessagePack into `InputMessage`, and forwards it through a bounded worker queue to the USB/IP HID injector.

## Collaborators

```text
Console UI
  -> @nictus/gateway (WASM) + @nictus/core (TypeScript)
  -> WebSocket /api/console/stream
  -> Broker
  -> Agent WebSocket /api/agent/stream
  -> app/agent
  -> nictus-core

Console browser <======== WebRTC media ========> Agent nictus-core
Console browser --- input data channel --------> Agent input worker
```

## Invariants and Failure Handling

- Discovery, authentication, and persistence are application concerns.
- The Broker can open a session only for a registered Agent with an attached transport.
- The reference Broker permits at most one active session per Agent.
- A session must select advertised desktop capabilities or a game exposed by the
  target Agent. Desktop and games therefore cannot stream on the same Agent at
  the same time.
- Media bytes never pass through the Broker.
- An advertised codec must be backed by an encoder that opens successfully on the shared Graphics device.
- Browser presentation requires WebGPU and an application-provided canvas.
- The Agent must stop capture before releasing WebRTC tracks and peer resources.

## Change Checklist

```powershell
cargo clippy -p nictus-core -p nictus-agent -p nictus-broker -p nictus-gateway --all-targets -- -D warnings
yarn workspace @nictus/core typecheck
yarn build:console
```

## Related Documents

- [End-to-end flows](ArchitectureFlows.md)
- [Lifecycle and threading](ArchitectureLifecycle.md)
- [Native SDK index](CoreSenderSdkIndex.md)
- [Browser SDK index](CoreReceiverSdkIndex.md)
