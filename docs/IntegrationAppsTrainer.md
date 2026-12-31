# Video Trainer

> `app/trainer` turns an input video into an in-memory AV1 NVENC/D3D11VA round
> trip and exposes it through separate training and WebGPU validation binaries.

## Read This When

Read this page before changing video-file training, checkpoint validation,
temporary video encoding, validation pacing, or the WebGPU comparison window.

## Responsibilities

`nictus-trainer-app`:

- Demuxes AV1, AVC, or HEVC input without writing temporary packets to disk.
- Decodes the source, compresses it through `nictus-core` AV1 NVENC at the
  selected bitrate, and decodes the compressed packet through D3D11VA.
- Downloads compressed luma for every frame and optionally downloads source
  luma when the consumer needs a training target.
- Trains `nictus-trainer::LumaTrainer` from the compressed frame and the
  original-minus-compressed target, then saves a checkpoint and exports ONNX.
- Restores a checkpoint for validation, runs full-frame inference, and renders
  compressed and enhanced luminance side by side through WebGPU.

The source-agnostic model, loss, optimizer, checkpoint format, inference API,
and ONNX exporter remain in `crates/trainer`. It has no executable target and
does not depend on FFmpeg, Core, Winit, or WGPU presentation surfaces.

## Source Map

| Item                         | Path                              |
| ---------------------------- | --------------------------------- |
| Shared video settings        | `app/trainer/src/cli.rs`          |
| In-memory codec round trip   | `app/trainer/src/video.rs`        |
| Training entry               | `app/trainer/src/train.rs`        |
| Validation entry and window  | `app/trainer/src/validate.rs`     |
| Model and checkpoint library | `crates/trainer/src/lib.rs`       |
| Full-frame inference         | `crates/trainer/src/inference.rs` |
| Package and binary targets   | `app/trainer/Cargo.toml`          |

## Design

### Shared round trip

Both binaries open the same `VideoRoundTrip`. It owns FFmpeg demuxing, the
source D3D11VA decoder, the AV1 NVENC encoder, and the compressed D3D11VA
decoder. The encoder and decoder are fed frame by frame, so the callback
provides backpressure without an unbounded in-memory queue.

Each `RoundTripFrame` contains the source presentation timestamp and compressed
luma, plus original luma when requested. Training requests the original to
construct the supervised difference. Validation disables that download because
its side-by-side comparison is specifically compressed versus model-enhanced.

The round trip never writes packets to disk. `--bitrate` sets AV1 NVENC target
allocation and accepts bits per second or `K`/`M`/`G` suffixes. Frame rate is
read from the input stream by default; `--fps` overrides containers without
reliable timing metadata.

### Training

`nictus-trainer` connects each round-trip pair to `TrainingIngress` from a
source thread. The main thread consumes bounded batches through
`FrameReceiver`, logs optimizer metrics, saves the checkpoint, and exports the
dynamic ONNX graph. The producer does not sleep at the source frame rate:
ingress backpressure makes encoding follow actual training consumption.

### Validation

`nictus-validate` loads the checkpoint with `LumaEnhancer`, enhances each
compressed frame, and sends the two luminance buffers to the UI thread through
a two-frame bounded channel. It paces the comparison using source presentation
timestamps. When processing falls behind, it drops no frames and catches up
without sleeping; when processing is fast enough, the window follows the source
frame rate.

The Winit window owns a dedicated WGPU surface. Compressed and enhanced frames
are uploaded as `R8Unorm` textures. One WGSL pipeline samples each texture into
its own aspect-fitted left or right viewport. The window keeps the final frame
visible until it is closed.

## Implementation

The temporary stream uses AV1 NVENC and requires an NVIDIA adapter with D3D11
video support and AV1 encode/decode. The source texture is downloaded at the
model boundary because Burn WGPU does not expose an external D3D11 texture
import. The validation surface is a separate WGPU device from Burn's model
device; comparison rendering does not add another D3D11-to-WGPU bridge.

```powershell
$env:PATH = "D:\Projects\nictus\third_party\ffmpeg\bin;$env:PATH"

cargo run -p nictus-trainer-app --bin nictus-trainer -- `
  --input .\samples\input.mp4 `
  --bitrate 2M `
  --checkpoint .\checkpoints\nictus-luma `
  --onnx .\models\nictus-luma.onnx

cargo run -p nictus-trainer-app --bin nictus-validate -- `
  --input .\samples\input.mp4 `
  --bitrate 2M `
  --checkpoint .\checkpoints\nictus-luma
```

## Collaborators

```text
input video
  -> FFmpeg demux
  -> nictus-core D3D11VA decode
  -> nictus-core AV1 NVENC encode
  -> nictus-core AV1 D3D11VA decode
  -> VideoRoundTrip callback
       -> TrainingIngress -> LumaTrainer -> checkpoint + ONNX
       -> LumaEnhancer -> WGPU validation window
```

## Invariants and Failure Handling

- Temporary packets and frames remain in memory.
- One callback completion releases capacity for the next encoded/decoded pair.
- Checkpoint loading reads the architecture from `model-config.txt`; callers do
  not choose a mismatched runtime model shape.
- Validation preserves frame order and source presentation spacing.
- Closing the validation window drops the bounded receiver; the producer then
  stops at its next send instead of continuing hidden work.
- The WebGPU surface and both frame textures are owned only by the UI thread.

## Change Checklist

```powershell
yarn check:build
cargo check -p nictus-trainer -p nictus-trainer-app --all-targets
```

Runtime testing requires an NVIDIA D3D11 adapter and must be performed by the
user with a real input video.

## Related Documents

- [Training library](../crates/trainer/README.md)
- [Decoder backends](CoreSenderCodecDecoderBackends.md)
- [Encoder backends](CoreSenderCodecEncoderBackends.md)
- [Build guide](Build.md)
