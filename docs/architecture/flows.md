# End-to-End Flows

> This page connects registration, signaling, video, audio, input, statistics, and shutdown in the order of one real session.

## Read This When

Read this page to locate the stage where a symptom appears or to change behavior that crosses Agent, Broker, Core, and Console.

## Responsibilities

This is a cross-module sequence map. It does not replace module pages for detailed implementation and ownership rules.

## Source Map

| Stage                          | Path                                                |
| ------------------------------ | --------------------------------------------------- |
| Agent startup and registration | `app/agent/src/main.rs`, `app/agent/src/broker.rs`  |
| Broker session validation      | `app/broker/src/service.rs`                         |
| Gateway session bridge         | `gateway/src/broker.rs`, `gateway/src/agent.rs`     |
| Agent session adaptation       | `app/agent/src/session.rs`                          |
| Native desktop session         | `core/src/sender/desktop.rs`                        |
| Browser session facade         | `core/receiver/src/media/session.ts`                |
| Browser signaling              | `core/receiver/src/session/signaling.ts`            |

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

The native `SenderSession::start()` API still supports a native offerer, but the reference Agent and Console combination does not call it.

## Implementation

### 1. Initialization

The Agent parses its command-line options, creates `nictus_core::Runtime`, and calls `runtime.create_nictus_with_adapter_selection(...)` with the selected adapter policy. `AdapterSelector` chooses one DXGI adapter and fixes one shared D3D11 device for the instance.

### 2. Registration and Capabilities

The Agent converts enabled codecs and deduplicated configured resolutions and frame rates into Gateway `VideoCapabilities`. The Broker allocates an Agent UUID, then broadcasts `AgentOnline` after the Agent opens its tonic session relay and that relay is attached.

### 3. Session Creation

The Console selects settings supported by the Agent. The Broker validates:

- Non-zero FPS, bitrate, width, and height.
- A registered Agent with an attached relay.
- No existing active session for that Agent.
- Codec, resolution, and FPS are present in the Agent capability lists.

The Broker creates the immutable session record, attaches the shared ICE server list, and sends an `Open` message through the Agent relay.

### 4. Signaling

The browser `SignalChannel` creates and applies the local offer. ICE candidates are delivered through the provider's stream or the application's signaling callbacks. Candidates that arrive before a remote description are queued and drained in arrival order after `setRemoteDescription` succeeds.

The Agent `SessionSignaling` adapter converts core signals to Gateway signals and sends them through a bounded queue. Remote messages enter `DesktopSender::on_signal` from a separate Gateway signal stream.

### 5. Video

```text
WGC BGRA frame
  -> VideoFrameLimiter
  -> TextureSlots::reserve
  -> D3D11 VideoProcessor scale + BGRA/RGBA -> NV12
  -> VideoCapturedFrame
  -> SenderMediaHandle::submit_video
  -> librtc VideoAdapter
  -> injected FFmpeg encoder factory
  -> RTP / SRTP
  -> browser decoder
  -> MediaStreamTrackProcessor (WebGPU) or <video> (fallback)
```

The original WGC frame is valid only during `on_frame_arrived`, so the capture layer converts it into a HAL texture lease before invoking the sink. If every slot is occupied, the newest frame is dropped; the path never waits or queues a stale frame.

### 6. Audio

CPAL/WASAPI output loopback produces the device's native sample format. The real-time callback immediately copies each block into a bounded queue. A dedicated worker converts samples to interleaved `f32`, then FFmpeg `libswresample` resamples and chunks the stream into fixed S16 PCM blocks. Each block enters the WebRTC audio track through `SenderMediaHandle::submit_audio`.

### 7. Input

The browser creates an `input` data channel with ordered delivery and no retransmissions. `ConnectionInputController` starts DOM capture only when control is enabled, an element is attached, and the channel is open.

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
  -> drop Runtime
```

`DesktopSender` field order, `Drop` implementations, and the Agent session thread scope preserve this order.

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
- The native video fallback rejects `FrameTextureProcessor`.
- Failed WebGPU initialization is a capability failure only through `WebGpuUnavailableError`; other application contract errors fail session creation.

## Change Checklist

| Change                  | Minimum checks                                                                                                |
| ----------------------- | ------------------------------------------------------------------------------------------------------------- |
| Rust public API         | `cargo build -p nictus-agent`, `cargo test -p nictus-core --doc`                                              |
| Rust workspace behavior | `cargo clippy -p nictus-core -p nictus-agent -p nictus-broker -p nictus-gateway --all-targets -- -D warnings` |
| TypeScript SDK          | `yarn workspace @nictus/core typecheck`                                                                       |
| Console                 | `yarn build:console`                                                                                          |

## Related Documents

- [System overview](system.md)
- [Lifecycle and threading](lifecycle.md)
- [Desktop media session](../core/sdk/desktop-session.md)
- [WebRTC encoder adapter](../core/codec/webrtc-adapter.md)
- [Browser render backends](../core/receiver/render/backend.md)
