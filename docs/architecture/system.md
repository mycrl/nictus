# System Overview

> Nictus separates discovery and session coordination from peer-to-peer media, then carries keyboard and mouse input back to the Agent over a reverse WebRTC data channel.

## Read This When

Read this page to understand module boundaries, decide whether a change belongs in `core`, `gateway`, or a reference application, or identify which layer owns networking and media.

## Responsibilities

Nictus has four cooperating planes:

| Plane     | Main components                                            | Responsibility                                                                     |
| --------- | ---------------------------------------------------------- | ---------------------------------------------------------------------------------- |
| Control   | Agent, Broker, Console                                     | Agent registration, capability discovery, session creation, previews, and presence |
| Signaling | Gateway, protorpc, WebSocket                               | SDP and ICE forwarding; it does not carry WebRTC media                             |
| Media     | `core/sender`, browser WebRTC, `core/receiver`             | Capture, conversion, encoding, RTP, decoding, and presentation                     |
| Input     | Browser input controller, `input` data channel, USB/IP HID | Console-to-Agent keyboard and mouse delivery                                       |

## Source Map

| Area                  | Path                                   |
| --------------------- | -------------------------------------- |
| Native SDK root       | `core/sender/src/lib.rs`               |
| Native media session  | `core/sender/src/session.rs`           |
| Desktop adapter       | `core/sender/src/desktop.rs`           |
| Browser SDK           | `core/receiver/src/index.ts`           |
| Browser media session | `core/receiver/src/media/session.ts`   |
| Gateway protocol      | `gateway/src/lib.rs`                   |
| Agent application     | `apps/agent/src/agent.rs`              |
| Broker application    | `apps/broker/src/transport.rs`         |
| Console application   | `apps/console/src/services/gateway.ts` |

## Design

### SDK First

The reusable implementation lives in `core/sender` and `core/receiver`. The reference applications compose those SDKs:

- `apps/agent` loads `agent.toml`, registers capabilities, reconnects, and runs each session on its own thread.
- `apps/broker` maintains online Agents, session occupancy, ICE configuration, previews, and signaling bridges.
- `apps/console` owns discovery UI, input attachment, application output elements, and real statistics presentation.

### Media Bypasses the Broker

The Broker does not forward video or audio. It supplies the same ICE servers and immutable session metadata to both peers; the Agent and browser then establish a peer-to-peer WebRTC connection.

### Shared Graphics Device

One `Nictus` instance owns one `Arc<Graphics>`. Desktop capture, GPU conversion, and hardware encoding must use that same D3D11 device. Cross-device sharing of raw textures is intentionally unsupported.

### Transport-Neutral Core Types

`core::session` defines its own `Signal`, `SessionInfo`, and `VideoSettings`. Core does not depend on Gateway or protorpc. Applications adapt Gateway values into core values and back.

## Implementation

The Agent starts the native SDK, constructs a shared `Nictus`, validates configured encoders and resolutions against the selected Graphics device, and registers through a Gateway WebSocket. The Console queries the Broker, selects parameters from the advertised Agent capabilities, and requests a session.

The Browser receiver normally acts as the WebRTC offerer. Its offer reaches the Agent through the Broker signaling bridge. `DesktopMediaSession::on_signal` applies the remote description, generates an answer, sets the local description, and emits the answer and local ICE candidates through the application's `MediaSessionSignaling` implementation.

The native media path uses Windows Graphics Capture, reusable NV12 texture slots, libplacebo format conversion, a WebRTC video adapter, and an injected FFmpeg encoder factory. The browser consumes the decoded track through either `MediaStreamTrackProcessor` plus WebGPU or a native `<video>` element.

System audio is captured from the Windows output loopback, resampled by FFmpeg, chunked as interleaved S16 PCM, and submitted to the WebRTC audio track.

The browser creates a data channel labeled `input`. The Agent accepts only that channel, decodes MessagePack into `InputMessage`, and forwards it through a bounded worker queue to the USB/IP HID injector.

## Collaborators

```text
Console UI
  -> @nictus/gateway (WASM) + @nictus/core (TypeScript)
  -> WebSocket /api/console/stream
  -> Broker
  -> Agent WebSocket /api/agent/stream
  -> apps/agent
  -> nictus-core

Console browser <======== WebRTC media ========> Agent nictus-core
Console browser --- input data channel --------> Agent input worker
```

## Invariants and Failure Handling

- Discovery, authentication, and persistence are application concerns.
- The Broker can open a session only for a registered Agent with an attached transport.
- The reference Broker permits at most one active session per Agent.
- Media bytes never pass through the Broker.
- An advertised codec must be backed by an encoder that opens successfully on the shared Graphics device.
- `auto` presentation may fall back from WebGPU to native video; explicit `webgpu` mode does not silently fall back.
- The Agent must stop capture before releasing WebRTC tracks and peer resources.

## Change Checklist

```powershell
cargo clippy -p nictus-core -p nictus-agent -p nictus-broker -p nictus-gateway --all-targets -- -D warnings
yarn workspace @nictus/core typecheck
yarn build:console
```

## Related Documents

- [End-to-end flows](flows.md)
- [Lifecycle and threading](lifecycle.md)
- [Native SDK index](../core/sender/sdk/README.md)
- [Browser SDK index](../core/receiver/sdk/README.md)
