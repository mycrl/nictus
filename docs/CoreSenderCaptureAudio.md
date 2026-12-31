# Audio Capture

> System audio is captured from the Windows output endpoint through CPAL/WASAPI loopback. The real-time callback only copies each native block into a bounded queue; normalization, resampling, chunking, and WebRTC submission run on a dedicated audio processing worker.

## Read This When

Read this page before changing audio devices, sample formats, channel layouts, chunk timing, or the sink contract.

## Responsibilities

- Enumerate output endpoints usable for loopback capture.
- Open the default or named output endpoint.
- Accept CPAL sample formats in the real-time callback.
- Copy callback-owned data into reusable aligned buffers.
- Keep conversion and downstream media work off the device callback thread.
- Resample, rechunk, and deliver fixed-size S16 frames with timestamps.

## Source Map

| Item                   | Path                                 |
| ---------------------- | ------------------------------------ |
| Audio capture          | `core/sender/src/capture/audio.rs`   |
| FFmpeg audio converter | `core/sender/src/convert/audio.rs`   |
| Capture audio sink     | `core/sender/src/session/capture.rs` |

## Design

### Default Output Format

The default capture options are:

```text
sample_rate       = 48,000 Hz
channels          = 2
frame_duration_ms = 10
```

Every sink callback receives exactly `sample_rate * frame_duration_ms / 1000` PCM frames, interleaved by channel.

### Device Selection

`device: None` selects the Windows default output device. A named device is matched against the names returned by `list_audio_devices()`.

The capture stream is built as an input stream on an output device, which provides WASAPI output loopback on Windows.

### Input Format Normalization

CPAL may expose integer or floating-point samples. The device callback copies the native block without interpreting it. The processing worker then converts supported formats to normalized `f32`, and the explicit `F32` path uses the copied bytes directly.

DSD formats and unknown formats are rejected as unsupported.

## Implementation

### Opening Capture

`AudioCapture::new_with_options`:

1. Obtains the CPAL host and selected output device.
2. Reads the default output configuration.
3. Validates the sample format.
4. Builds an `AudioConverter` from input rate/channels to output rate/channels and chunk size.
5. Starts a dedicated audio processing worker and preallocates its reusable block buffers.
6. Builds a raw CPAL input stream.
7. Stores the stream and worker but does not start playback.

### Data Callback

```text
WASAPI data block
  -> elapsed timestamp
  -> copy bytes into an aligned reusable buffer
  -> non-blocking bounded queue

Audio processing worker
  -> normalize samples to f32
  -> AudioConverter::process
  -> zero or more fixed S16 chunks
  -> AudioSink::on_audio
```

The CPAL callback never waits for the worker. The queue capacity is bounded; when no buffer or queue slot is available, the newest block is dropped and counted. The worker reports dropped blocks without logging from the real-time callback.

Invalid sample data, conversion failure, or worker termination disables further callback processing for that stream instance.

### Start and Stop

`start()` calls `Stream::play()` and records the running state. `stop()` calls `Stream::pause()`. Both are idempotent for the stored state. `Drop` attempts to stop the stream.

## Collaborators

| Collaborator                        | Interaction                                              |
| ----------------------------------- | -------------------------------------------------------- |
| `AudioConverter`                    | Resamples, changes channel count, and emits fixed chunks |
| `DesktopAudioSink`                  | Copies `AudioFrameView` into owned `media::AudioFrame`   |
| `MediaPublisher`                    | Publishes the PCM frame to the WebRTC audio track        |
| `list_audio_devices` / Agent config | Select a named or default endpoint                       |

## Invariants and Failure Handling

- Output rate, channel count, and frame duration must be positive.
- Chunk frame count must fit in `u32` and be non-zero.
- Sink callbacks run on the dedicated audio processing thread.
- The CPAL callback performs no sample conversion, resampling, chunking, or WebRTC submission.
- Queue insertion and reusable-buffer acquisition are non-blocking.
- The sink receives borrowed samples valid only for the worker callback.
- Queue saturation drops captured blocks instead of increasing latency.
- A stream error callback logs the WASAPI failure; open/start errors are returned to the caller.
- Audio capture does not own reconnect policy.

## Change Checklist

```powershell
cargo test -p nictus-core --doc
cargo clippy -p nictus-core -p nictus-agent --all-targets -- -D warnings
```

Device selection, loopback, sample-format coverage, and audible output require user validation on Windows.

## Related Documents

- [Audio conversion](CoreSenderConvertAudio.md)
- [Capture media session](CoreSenderSdkCaptureSession.md)
- [Track and media ownership](CoreSenderRtcTracksMedia.md)
