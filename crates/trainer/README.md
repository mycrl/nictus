# Nictus trainer

`nictus-trainer` is the source-agnostic Rust library for the Nictus luminance
residual model. It owns the network, losses, optimizer, patch sampling,
checkpoints, inference, and ONNX export. It contains no executable, screen
capture, container parsing, video codec, or windowing.

## Source contract

Each producer supplies two immutable, row-major single-channel frames with the
same `FrameKey`:

- `LumaFrame`: normalized observed model input in `[0, 1]`.
- `DifferenceFrame`: supervised normalized correction
  `target_luminance - input_luminance`, with finite samples in `[-1, 1]`.

The pair is valid only when `input + difference` stays in `[0, 1]`. Frames may
arrive in either order. Matching is by `(source_id, frame_id)`; frame IDs do not
have to be consecutive because temporal stream semantics belong to the source.

```rust
use nictus_trainer::{
    DifferenceFrame, FrameKey, LumaFrame, PushError, TrainingIngress, FramePush,
};

fn submit(ingress: &TrainingIngress, frame_id: u64, input: Vec<f32>, delta: Vec<f32>)
    -> Result<(), PushError>
{
    let key = FrameKey::new(7, frame_id);
    let frame = LumaFrame::new(key, 1920, 1080, input)
        .expect("producer made a valid luminance frame");
    let difference = DifferenceFrame::new(key, 1920, 1080, delta)
        .expect("producer made a valid target difference");

    // Separate pushes are paired automatically. Use try_push_pair to enqueue
    // both atomically, or the inherent blocking/timeout methods for backpressure.
    ingress.try_push_frame(frame)?;
    ingress.try_push_difference(difference)
}
```

`TrainingIngress` is cloneable and thread-safe. It is bounded independently for
complete pairs, unmatched frames, and unmatched differences. Every push method
has a non-blocking `try_` variant through `FramePush`; `TrainingIngress` also
offers blocking and timeout variants. A full queue never stalls the producer
unless it explicitly chooses a blocking method.

## Training

`LumaTrainer` owns a Burn model and AdamW state. Construction uses a concrete
`Device`; the trainer enables Burn's autodiff context itself.

The processor crops `patch_size + 2 * halo` pixels from every accepted source
frame, introduces the halo context to the convolutional network, and computes
the losses only on the central `patch_size` square. The current objective is
the original Charbonnier reconstruction, spatial-gradient mismatch, and
predicted-residual L1 terms. Temporal losses require a source API that
explicitly groups motion windows and are not inferred from frame ID ordering.

The default `wgpu` crate feature runs training through Burn's native GPU
backend. The `flex` feature is a small pure-Rust CPU backend intended for tests
and correctness checks.

## Inference

`LumaEnhancer` restores a model from a checkpoint and enhances one full
row-major luminance frame:

```rust
use burn::tensor::Device;
use nictus_trainer::inference::LumaEnhancer;

let enhancer = LumaEnhancer::from_checkpoint(
    Device::wgpu(Default::default()),
    "checkpoints/nictus-luma",
)?;
let enhanced = enhancer.enhance(width, height, &compressed_luminance)?;
```

## Checkpoints

`LumaTrainer::save_checkpoint` writes these files into a directory:

- `model.bpk`: model parameters.
- `optimizer.bpk`: AdamW state.
- `model-config.txt`: architecture configuration required for export.
- `step.txt`: completed optimizer steps.

`LumaTrainer::load_checkpoint` restores the same directory when given the same
training configuration and backend.

## ONNX export

`export_checkpoint_to_onnx` takes the trainer checkpoint directory and an ONNX
output path. It loads the saved model, exports a dynamic `[batch, 1, height,
width]` graph with opset 18, names the input `luma` and output `residual`, and
atomically writes the ONNX bytes:

```rust
nictus_trainer::export_checkpoint_to_onnx(
    "checkpoints/luma",
    "models/luma.onnx",
)?;
```

Run the synthetic producer/consumer example with:

```powershell
cargo run -p nictus-trainer --example push_frames
```

The export example trains briefly, saves a checkpoint, and then converts that
checkpoint to ONNX:

```powershell
cargo run -p nictus-trainer --example export_onnx
```

## Applications

Video-file processing and user interfaces belong to `app/trainer`:

- `nictus-trainer`: demuxes and encodes a source video through an in-memory
  AV1 NVENC/D3D11VA round trip, then drives the training ingress.
- `nictus-validate`: runs the same round trip, enhances each decoded compressed
  frame with a checkpoint, and compares both luminance images side by side in a
  native WebGPU window.

```powershell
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
