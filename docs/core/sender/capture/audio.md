# Audio Capture

> System audio is captured from the Windows output endpoint through CPAL/WASAPI loopback, normalized to interleaved `f32`, and converted by FFmpeg into fixed S16 PCM chunks.

## Read This When

Read this page before changing audio devices, sample formats, channel layouts, chunk timing, or the sink contract.

## Responsibilities

- Enumerate output endpoints usable for loopback capture.
- Open the default or named output endpoint.
- Accept CPAL sample formats and normalize them to `f32`.
- Resample and rechunk through `AudioConverter`.
- Deliver fixed-size S16 frames with timestamps.

## Source Map

| Item                   | Path                               |
| ---------------------- | ---------------------------------- |
| Audio capture          | `core/sender/src/capture/audio.rs` |
| FFmpeg audio converter | `core/sender/src/convert/audio.rs` |
| Desktop audio sink     | `core/sender/src/desktop.rs`       |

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

CPAL may expose integer or floating-point samples. Supported formats are converted to normalized `f32`. The explicit `F32` path uses the raw slice when possible; other formats use typed sample iterators.

DSD formats and unknown formats are rejected as unsupported.

## Implementation

### Opening Capture

`AudioCapture::new_with_options`:

1. Obtains the CPAL host and selected output device.
2. Reads the default output configuration.
3. Validates the sample format.
4. Builds an `AudioConverter` from input rate/channels to output rate/channels and chunk size.
5. Builds a raw CPAL input stream.
6. Stores the stream and sink but does not start playback.

### Data Callback

```text
WASAPI data block
  -> elapsed timestamp
  -> normalize samples to f32
  -> AudioConverter::process
  -> zero or more fixed S16 chunks
  -> AudioSink::on_audio
```

The callback maintains an `active` flag. Invalid sample slices, conversion failure, or a sink indicating stop disable further processing for that stream instance.

### Start and Stop

`start()` calls `Stream::play()` and records the running state. `stop()` calls `Stream::pause()`. Both are idempotent for the stored state. `Drop` attempts to stop the stream.

## Collaborators

| Collaborator                        | Interaction                                              |
| ----------------------------------- | -------------------------------------------------------- |
| `AudioConverter`                    | Resamples, changes channel count, and emits fixed chunks |
| `DesktopAudioSink`                  | Copies chunk samples into codec `AudioFrame`             |
| `MediaSessionMedia`                 | Submits the PCM frame to the WebRTC audio track          |
| `list_audio_devices` / Agent config | Select a named or default endpoint                       |

## Invariants and Failure Handling

- Output rate, channel count, and frame duration must be positive.
- Chunk frame count must fit in `u32` and be non-zero.
- Sink callbacks run on the audio thread and must not block.
- The sink receives borrowed samples valid only for the callback.
- A stream error callback logs the WASAPI failure; open/start errors are returned to the caller.
- Audio capture does not own reconnect policy.

## Change Checklist

```powershell
cargo test -p nictus-core --doc
cargo clippy -p nictus-core -p nictus-agent --all-targets -- -D warnings
```

Device selection, loopback, sample-format coverage, and audible output require user validation on Windows.

## Related Documents

- [Audio conversion](../convert/audio.md)
- [Desktop media session](../sdk/desktop-session.md)
- [Track and media ownership](../streamer/tracks-media.md)
