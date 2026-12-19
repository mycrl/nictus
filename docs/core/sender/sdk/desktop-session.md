# Desktop Sender

> `DesktopSender` layers Windows desktop capture, system-audio loopback, and optional browser input onto the source-agnostic `SenderSession`.

## Read This When

Read this page before changing desktop capture startup, frame timestamps, input attachment, hardware-encoder requirements, or desktop teardown order.

## Responsibilities

`DesktopSender` owns:

- The core `SenderSession`.
- A desktop capture controller and worker thread.
- Optional WGC video capture.
- Optional WASAPI system-audio capture.
- Optional input worker, USB/IP injection, and cursor monitor.

## Source Map

| Item                           | Path                         |
| ------------------------------ | ---------------------------- |
| Desktop adapter                | `core/src/sender/desktop.rs` |
| WGC and audio capture          | `core/src/sender/capture/`   |
| Sender texture slots and leases | `core/src/sender/texture_slots.rs` and `core/src/graphics/texture.rs` |
| Input worker and HID service   | `core/src/input/`     |
| Core session                   | `core/src/session.rs` |

## Design

### Attachment Order

`DesktopSender::attach` first creates and attaches input, then creates the capture controller, then stores the core media session. This order establishes the shutdown strategy: input stops first, capture releases devices next, and WebRTC releases last.

### One Capture Worker per Session

`DesktopCaptureController` starts a thread named `nictus-capture`. The worker creates audio capture and WGC capture and retains both until it receives a stop message. Startup errors are sent back to the constructor before `attach` returns.

### Timestamp Anchoring

WGC timestamps are relative to the capture source. `DesktopVideoSink` anchors the first frame to the Unix clock and derives subsequent timestamps from the WGC presentation time. Repeated or non-monotonic timestamps are advanced by at least one microsecond.

## Implementation

### Configuration

`DesktopSenderConfig` requires a `MonitorInfo` and controls:

- Optional `AudioCaptureOptions`.
- Cursor inclusion.
- Capture border drawing.
- Remote input enablement.

`Nictus::create_desktop_sender` validates that the selected encoder is hardware-backed, sets `audio_enabled` from the desktop config, creates the core `SenderSession`, and calls `attach`. The shared argument order is `(config, session, signaling, desktop)`.

### Input Attachment

When input is enabled:

1. `InputWorker::start` starts the cursor monitor and input queue.
2. The core session receives an input handler that forwards to the worker dispatcher.
3. Cursor visibility is published through `SenderInputHandle`.

### Video Attachment

The capture worker creates a reusable NV12 `TextureSlots` pool at the requested session resolution. `VideoCapture` is configured with the monitor, output FPS, cursor, and border settings.

`DesktopVideoSink::on_frame`:

1. Drops the frame immediately if the media session is inactive.
2. Clones the HAL texture lease.
3. Computes an absolute Unix timestamp and monotonic RTP timestamp.
4. Creates a D3D11-backed `VideoFrame` with `VideoFrameType::Delta`.
5. Submits it to `SenderMediaHandle`.
6. Reports a one-time session error if WebRTC rejects the frame.

### Audio Attachment

`DesktopAudioSink::on_audio` copies the captured S16 chunk into a codec `AudioFrame` and submits it to the media handle. The chunk already has the output sample rate, channel count, frame count, and timestamp produced by the audio converter.

### Teardown

`DesktopSender::drop` logs the session and explicitly stops input. Field destruction then stops and joins the capture worker before dropping the `SenderSession`. `DesktopCaptureController::drop` sends the stop signal and joins the worker.

## Collaborators

| Collaborator            | Interaction                                 |
| ----------------------- | ------------------------------------------- |
| `capture::video`        | Produces NV12 HAL texture leases            |
| `capture::audio`        | Produces fixed S16 PCM chunks               |
| `sender::texture_slots` | Enforces bounded in-flight frame ownership  |
| `input::InputWorker`    | Decodes and injects remote input            |
| `session::SenderSession` | Owns tracks, signaling, and peer connection |

## Invariants and Failure Handling

- Desktop capture requires hardware encoding; software fallback is rejected before session creation.
- Capture frames are gated by `SenderMediaHandle::is_active`.
- WGC frames do not escape the capture callback as raw textures.
- The sink can report only one fatal desktop frame error through signaling.
- Capture startup is asynchronous but attachment waits for success or failure.
- The capture worker owns capture objects; the controller owns only stop and join handles.
- Teardown must not release tracks or peer resources while capture can still submit.

## Change Checklist

```powershell
cargo build -p nictus-agent
cargo clippy -p nictus-core -p nictus-agent --all-targets -- -D warnings
cargo test -p nictus-core --doc
```

Runtime capture, audio-device, monitor, and input behavior must be validated by the user on Windows hardware.

## Related Documents

- [SenderSession](sender-session.md)
- [Video capture](../capture/video.md)
- [Audio capture](../capture/audio.md)
- [Input worker and protocol](../input/protocol-and-worker.md)
