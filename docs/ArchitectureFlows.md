# End-to-End Flows

> This page connects registration, signaling, video, audio, input, statistics, and shutdown in the order of one real session.

## Read This When

Read this page to locate the stage where a symptom appears or to change behavior that crosses Agent, Broker, Core, and Console.

## Responsibilities

This is a cross-module sequence map. It does not replace module pages for detailed implementation and ownership rules.

## Source Map

| Stage                           | Path                                                          |
| ------------------------------- | ------------------------------------------------------------- |
| Agent configuration and startup | `app/agent/src/configure.rs`, `app/agent/src/main.rs`         |
| Agent Broker registration       | `app/agent/src/service/mod.rs`                                |
| Broker session validation       | `app/broker/src/service.rs`                                   |
| Gateway session bridge          | `crates/gateway/src/broker.rs`, `crates/gateway/src/agent.rs` |
| Agent session routing           | `app/agent/src/service/session/mod.rs`                        |
| Monitor capture adaptation      | `app/agent/src/service/session/mod.rs`                        |
| Game bridge session             | `app/agent/src/service/session/child.rs`                      |
| Native capture session          | `core/sender/src/session/capture.rs`                          |
| Browser session facade          | `core/receiver/src/session/session.ts`                        |
| Browser signaling               | `core/receiver/src/rtc/signaling.ts`                          |

## Design

### Session Roles

In the reference Console, the browser receiver is the offerer:

```text
Browser createOffer
  -> Broker signaling stream
  -> Agent on_signal(Offer)
  -> Agent createAnswer
  -> Broker signaling stream
  -> Browser setRemoteDescription(Answer)
```

The native `MediaSession::start()` API still supports a native offerer, but the reference Agent and Console combination does not call it.

## Implementation

### 1. Initialization

The Agent reads its JSON configuration file and builds its Source catalog. Each
`monitor` entry becomes one monitor Source, and each `game` entry becomes one
game Source. Source identifiers are generated while the configuration is
deserialized. No game process is started during Agent initialization.

### 2. Registration and Capabilities

For each Source, the Agent sends its configured codec, resolution, frame-rate,
and target-bitrate lists as one `Capabilities` record. It registers one `Agent`
record containing its configured ID, name, and Sources. The Broker validates the
record and attaches the Agent transport; it does not allocate or replace the
Agent ID.

### 3. Session Creation

The Console selects an Agent Source and one supported codec, resolution, frame
rate, and bitrate. The Broker validates:

- Non-empty Agent and Source identifiers plus a non-zero frame rate and bitrate.
- A registered Agent with an attached transport.
- The selected Source is advertised by that Agent.
- The codec, resolution, frame rate, and bitrate are present in the Source's
  `Capabilities` lists.
- No existing active session for that Agent.

The Console sends those parameters in the `OpenSession` request header. The
Broker atomically reserves the Agent, sets `AgentState.status_code = occupied`,
and broadcasts an `AgentEvent` so other Consoles disable that Agent. It creates an
internal session key, adds its ICE configuration, and opens the same
`AgentSession.OpenSession` RPC to the Agent with the complete request header.
The Broker then returns its ICE configuration in the Console response header.
When the session closes or fails to open, the Broker restores
`AgentState.status_code = available` and broadcasts another `AgentEvent`. The
bidirectional stream carries only SDP and ICE events. Monitor Sources capture
the configured display with Agent-owned Core media. Game Sources launch the
game, wait for its process to connect through the named-pipe bridge, and let the
game process own capture, media, audio, and input. WebRTC signaling is relayed
in both directions over that pipe.

### 4. Signaling

The browser `SignalChannel` creates and applies the local offer. Local ICE
candidates are held until the initial offer or answer has been written, then
flushed in arrival order. Remote candidates that arrive before a remote
description are queued and drained after `setRemoteDescription` succeeds.

The Agent `SessionSignaling` adapter converts core signals to Gateway signals and sends them through a bounded queue. Remote messages enter `CaptureMediaSession::on_signal` from a separate Gateway signal stream.

### 5. Video

```text
WGC BGRA frame
  -> VideoFrameLimiter
  -> TexturePool::prepare
  -> D3D11 Video Processor scale + BGRA/RGBA -> NV12
  -> VideoCapturedFrame
  -> MediaPublisher::publish_video
  -> librtc VideoAdapter
  -> injected FFmpeg encoder factory
  -> RTP / SRTP
  -> browser decoder
  -> MediaStreamTrackProcessor
  -> WebGPU canvas
```

The original WGC frame is valid only during `on_frame_arrived`, so the capture
layer converts it into a media texture lease before invoking the sink. If every
pool entry is occupied, the newest frame is dropped; the path never waits or
queues a stale frame.

### 6. Audio

CPAL/WASAPI output loopback produces the device's native sample format. The
real-time callback immediately copies each block into a bounded queue. A
dedicated worker converts samples to interleaved `f32`, then FFmpeg
`libswresample` resamples and chunks the stream into fixed S16 PCM blocks. Each
borrowed `AudioFrameView` is copied into an owned `AudioFrame` and enters the
WebRTC audio track through `MediaPublisher::publish_audio`.

### 7. Input

The browser creates an `input` data channel with ordered delivery and no
retransmissions. `InputSession` starts DOM capture only when control is enabled,
an element is attached, and the channel is open.

- Visible host cursor: mouse events use normalized absolute positions inside the visible video area.
- Hidden host cursor: the browser requests Pointer Lock and sends relative movement.
- Keyboard events prefer physical scan codes.
- Page blur, visibility loss, Pointer Lock exit, and input shutdown release every locally held key and button.

The Agent installs `SessionInputSink` on the `input` channel, decodes MessagePack, and hands the message to a bounded worker queue. The worker writes reports to a USB/IP HID device.

### 8. Statistics and Adaptive Buffering

`StreamStatsReader` reduces the browser RTC report to one `StreamStats` value containing RTT, bitrate, FPS, jitter, loss, decode, and jitter-buffer fields. The same cumulative sample feeds the adaptive jitter policy, which adjusts `jitterBufferTarget` from decode drops, freezes, and network minimum delay.

### 9. Shutdown

The required order is:

```text
stop input
  -> stop capture
  -> release tracks/data channels/peer connection
  -> drop Nictus and all WebRTC objects
  -> nictus_core::shutdown()
```

`CaptureMediaSession` field order, `Drop` implementations, and the Agent-owned session guard preserve this order.

## Collaborators

| Producer                 | Data                       | Consumer                            |
| ------------------------ | -------------------------- | ----------------------------------- |
| WGC                      | NV12 `Texture` lease       | librtc video track / FFmpeg adapter |
| WASAPI + audio converter | S16 PCM chunk              | WebRTC audio track                  |
| Browser input            | MessagePack `InputMessage` | Agent USB/IP HID                    |
| Agent cursor monitor     | `HostCursorStateMessage`   | Browser pointer mode                |
| Browser RTC stats        | Normalized `StreamStats`   | UI and jitter policy                |

## Invariants and Failure Handling

- Video and audio never traverse the control-plane signaling stream.
- Capture, conversion, and hardware encoding share one Graphics device.
- Running out of texture slots drops the newest frame and is an intentional low-latency policy.
- A full input queue drops new input and never blocks media.
- Native video timestamps become absolute Unix microseconds; RTP timestamps use the 90 kHz clock.
- The first frame after encoder initialization is forced to a keyframe.
- Browser presentation requires WebGPU and an application-provided canvas.
- Failed WebGPU initialization or an invalid canvas contract fails session creation.

## Change Checklist

| Change                  | Minimum checks                                                                                                |
| ----------------------- | ------------------------------------------------------------------------------------------------------------- |
| Rust public API         | `cargo build -p nictus-agent`, `cargo test -p nictus-core --doc`                                              |
| Rust workspace behavior | `cargo clippy -p nictus-core -p nictus-agent -p nictus-broker -p nictus-gateway --all-targets -- -D warnings` |
| TypeScript SDK          | `yarn workspace @nictus/core typecheck`                                                                       |
| Console                 | `yarn build:console`                                                                                          |

## Related Documents

- [System overview](ArchitectureSystem.md)
- [Lifecycle and threading](ArchitectureLifecycle.md)
- [Capture media session](CoreSenderSdkCaptureSession.md)
- [WebRTC encoder adapter](CoreSenderCodecWebrtcAdapter.md)
- [Media output service](CoreReceiverRenderOutput.md)
