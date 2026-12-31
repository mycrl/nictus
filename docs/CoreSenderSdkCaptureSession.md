# Capture Media Session

> `CaptureMediaSession` layers WGC monitor/window capture, system-audio loopback,
> and optional browser input onto a source-agnostic `MediaSession`.

## Read This When

Read this page before changing capture startup, frame timestamps, input attachment, hardware-encoder requirements, or capture teardown order.

## Responsibilities

`CaptureMediaSession` owns:

- The core `MediaSession`.
- A capture controller and worker thread.
- Optional WGC video capture.
- Optional WASAPI system-audio capture.
- Optional input worker, USB/IP injection, and cursor monitor.

## Source Map

| Item                          | Path                                 |
| ----------------------------- | ------------------------------------ |
| Capture media-session adapter | `core/sender/src/session/capture.rs` |
| WGC and audio capture         | `core/sender/src/capture/`           |
| Media textures and pools      | `core/sender/src/media/`             |
| Input worker and HID service  | `core/sender/src/input/`             |
| Core session                  | `core/sender/src/session/mod.rs`     |

## Design

### Attachment Order

`CaptureMediaSession::attach` first creates and attaches input, then creates the capture controller, then stores the core media session. This order establishes the shutdown strategy: input stops first, capture releases devices next, and WebRTC releases last.

### One Capture Worker per Session

`CaptureController` starts a thread named `nictus-capture`. The worker creates audio capture and WGC capture and retains both until it receives a stop message. Startup errors are sent back to the constructor before `attach` returns.

### Timestamp Anchoring

WGC timestamps are relative to the capture source. `CaptureVideoSink` anchors the first frame to the Unix clock and derives subsequent timestamps from the WGC presentation time. Repeated or non-monotonic timestamps are advanced by at least one microsecond.

## Implementation

### Configuration

`CaptureMediaSessionConfig::new(CaptureInfo)` selects either
`CaptureInfo::Monitor(monitor)` or `CaptureInfo::Window(window)` and controls:

- Optional `AudioCaptureOptions`.
- Cursor inclusion.
- Capture border drawing.
- Remote input enablement.

`Nictus::create_capture_media_session` is the only capture-backed creation entry.
It sets `audio_enabled` from the capture config, creates the source-agnostic
media session, and calls `attach`. Applications that own their frame source call
`Nictus::create_media_session` instead.

### Input Attachment

When input is enabled:

1. `InputWorker::start` starts the cursor monitor and input queue.
2. The core session receives an input handler that forwards to the worker dispatcher.
3. Cursor visibility is published through `HostCursorPublisher`.

### Video Attachment

`VideoCapture::new` creates a private reusable NV12 `TexturePool` at the
requested session resolution from the shared `Graphics`. The caller provides
the selected monitor or window target, output width, height, FPS, cursor, and
border settings; it does not pass the pool.

`CaptureVideoSink::on_frame`:

1. Drops the frame immediately if the media session is inactive.
2. Clones the graphics texture lease.
3. Computes an absolute Unix timestamp and monotonic RTP timestamp.
4. Creates a D3D11-backed `VideoFrame` with `VideoFrameType::Delta`.
5. Publishes it through `MediaPublisher`.
6. Reports a one-time session error if WebRTC rejects the frame.

### Audio Attachment

`CaptureAudioSink::on_audio` converts the borrowed `AudioFrameView` into an
owned `media::AudioFrame` and publishes it through `MediaPublisher`. The view
already has the output sample rate, channel count, frame count, and timestamp
produced by the audio converter.

### Teardown

`CaptureMediaSession::drop` logs the session and explicitly stops input. Field
destruction then stops and joins the capture worker before dropping the
`MediaSession`. `CaptureController::drop` sends the stop signal and joins the
worker.

## Collaborators

| Collaborator            | Interaction                                 |
| ----------------------- | ------------------------------------------- |
| `capture::video`        | Produces NV12 graphics texture leases       |
| `capture::audio`        | Produces fixed S16 PCM chunks               |
| `media::TexturePool`    | Enforces bounded in-flight frame ownership  |
| `input::InputWorker`    | Decodes and injects remote input            |
| `session::MediaSession` | Owns tracks, signaling, and peer connection |

## Invariants and Failure Handling

- Capture-backed video uses the same encoder selection as a source-agnostic
  session; an explicitly configured encoder must accept D3D11 texture frames.
- Capture frames are gated by `MediaPublisher::is_active`.
- WGC frames do not escape the capture callback as raw textures.
- The sink can report only one fatal capture-frame error through signaling.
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

- [MediaSession](CoreSenderSdkMediaSession.md)
- [Video capture](CoreSenderCaptureVideo.md)
- [Audio capture](CoreSenderCaptureAudio.md)
- [Input worker and protocol](CoreSenderInputProtocolAndWorker.md)
