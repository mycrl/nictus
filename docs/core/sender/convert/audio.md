# Audio Conversion

> Audio conversion uses FFmpeg `libswresample` plus an `AVAudioFifo` to turn interleaved `f32` input into fixed-size interleaved S16 PCM chunks with monotonic timestamps.

## Read This When

Read this page before changing audio rates, channel layouts, chunking, timestamps, or CAPAL-to-WebRTC audio handoff.

## Responsibilities

- Resample from the device rate to the requested output rate.
- Convert channel count and sample format.
- Buffer arbitrary input block sizes into fixed output chunks.
- Produce monotonically increasing chunk timestamps.

## Source Map

| Item                 | Path                                  |
| -------------------- | ------------------------------------- |
| Rust wrapper         | `core/sender/src/convert/audio.rs`    |
| C++ FFmpeg bridge    | `core/sender/cxx/convert/convert.cpp` |
| C ABI declarations   | `core/sender/cxx/convert/convert.h`   |
| Audio capture caller | `core/sender/src/capture/audio.rs`    |

## Design

The native converter owns:

- `SwrContext` for rate, channel, and sample-format conversion.
- `AVAudioFifo` for fixed chunk assembly.
- Output frame count.
- Next output timestamp.

Input is interleaved FLT (`f32`). Output is interleaved S16 with exactly `frame_frames` PCM frames per callback.

## Implementation

### Creation

Both input and output sample rates, channel counts, and the output chunk size must be positive and fit in `i32`.

The C++ bridge configures `swr_alloc_set_opts2` from:

```text
input:  interleaved f32, input rate, input channels
output: interleaved S16, output rate, output channels
```

The FIFO is allocated with enough initial capacity for four output chunks.

### Processing

Rust validates that the input sample count is divisible by the input channel count.

The C++ bridge:

1. Accounts for resampler delay.
2. Allocates enough temporary output space.
3. Calls `swr_convert`.
4. Writes converted frames into the FIFO.
5. Emits each complete fixed-size S16 chunk.

The Rust callback receives borrowed samples and must copy anything that must outlive the callback.

### Timestamps

On the first block, the bridge derives the initial output timestamp from:

```text
timestamp_us - duration(input_frames)
```

Each emitted chunk advances by the exact output chunk duration. The Rust wrapper reports non-negative durations to audio capture.

## Collaborators

| Collaborator        | Interaction                                            |
| ------------------- | ------------------------------------------------------ |
| CPAL/WASAPI capture | Supplies normalized interleaved `f32` blocks           |
| `AudioCapture`      | Configures converter and maps chunks to its sink frame |
| Desktop audio sink  | Copies S16 samples into `codec::AudioFrame`            |
| WebRTC audio track  | Receives final PCM frame                               |

## Invariants and Failure Handling

- Converter creation and processing errors are surfaced as `AudioError`.
- Callback return `false` stops chunk delivery without being treated as FFmpeg failure.
- The FIFO emits only complete fixed-size chunks.
- Timestamps are monotonic and based on output duration.
- `AudioConverter` is `Send` but not intended for concurrent mutation.
- The converter does not own the input slice or emitted sample data.

## Change Checklist

```powershell
cargo test -p nictus-core --doc
cargo clippy -p nictus-core --all-targets -- -D warnings
```

Audible output, device formats, resampling, and AV sync require user validation on Windows.

## Related Documents

- [Audio capture](../capture/audio.md)
- [Desktop media session](../sdk/desktop-session.md)
