# Nictus luminance training

This directory is an isolated Python project. It does not build or load the
Rust `nictus-core` crate and it never ships with the browser SDK.

## Environment

The project uses the `nictus-training` Conda environment with Python 3.12.
Create it from this directory:

```powershell
cd training
conda env create -f environment.yml
conda run -n nictus-training nictus-training doctor --config config.example.toml --probe-codecs
```

The PyTorch wheel comes from the CUDA 12.8 index. Use the CUDA wheel matching
the installed NVIDIA driver when recreating the environment on another machine.
The environment contains the CUDA runtime required by PyTorch; it does not need
a separate Conda CUDA toolkit.

## Live pipeline

WGC continuously supplies the primary monitor and its native resolution at a
fixed FPS. `monitor_index = 0`, `width = 0`, and `height = 0` mean automatic
primary selection; Windows' monitor enumeration order is resolved before model
and codec creation. A positive monitor index selects that WGC monitor explicitly.
Every bitrate
profile owns a persistent NVENC stream and NVDEC decoder on the same CUDA device
and primary context used by PyTorch.

The captured BGRA frame crosses a CPU staging buffer because
`windows-capture` exposes a mapped D3D11 staging view. It is uploaded once,
converted once to BT.709 limited-range NV12 and the clean FP32 luminance target,
and shared read-only by every NVENC session. NVENC packets are small CPU byte
buffers. NVDEC keeps decoded surfaces in device memory and returns RGB CUDA
tensors; luminance and patch batches remain in VRAM.

Each bitrate worker uses a strictly ordered FIFO: submitting a frame appends its
clean target, and every decoded frame pops the oldest target. B-frames,
lookahead, and extra encoder output delay are disabled, so packet and picture
order are identical. Codec timestamps are never used to pair training data.

This CPU staging boundary also makes integrated-GPU capture compatible with
dGPU encoding: WGC maps the monitor's D3D11 texture on its adapter, then the
owned BGRA bytes are uploaded to the configured NVIDIA CUDA device. It does not
rely on cross-adapter shared textures.

Training never drives encoder input. The encoders always consume the paced WGC
stream. If training falls behind, only old CUDA replay windows are overwritten.
No captured frame is written to disk.

The frozen encoder configurations mirror the NVIDIA profiles in `core/sender`:
H.264 uses P2 and Main, HEVC and AV1 use P3, all use ultra-low-latency tuning,
CBR, quarter-resolution multipass, spatial AQ strength 4, a two-second GOP, no
B-frames, no lookahead, and no output delay. Bitrate profiles change only the
target and its derived CBR maximum and VBV size. The adapter deliberately has no
software or PyAV fallback.

## Commands

Copy and edit `config.example.toml`, then run:

```powershell
conda run -n nictus-training nictus-training train --config config.toml
conda run -n nictus-training nictus-training validate --config config.toml --checkpoint runs/run-.../best.pt
conda run -n nictus-training nictus-training export --checkpoint runs/run-.../best.pt
```

Continue an interrupted run from its latest full training state:

```powershell
conda run -n nictus-training nictus-training train --config config.toml `
  --resume runs/run-.../latest.pt
```

By default `train` continues the existing model automatically: it first checks
the configured output root for `latest.pt`, then selects the newest legacy
`run-*/latest.pt`, and writes back to that directory instead of creating another
run. `--new` is the explicit opt-out and starts a separately initialized model.

`--resume` can still name an exact `.pt` checkpoint or run directory and resolves
the directory's `latest.pt`. Resuming
restores model weights, optimizer moments, GradScaler, random state, and the
current step, then writes back into the same run directory. `best.pt` keeps
tracking the best fixed-validation result across resumes. Increase
`training.steps` before resuming to extend a run. Capture resolution and model
architecture must match the checkpoint; capture FPS, codec, bitrate profiles,
learning rate, and other data/optimizer settings may change for continued
training.

The PySide6 preview window shows the original WGC frame and one NVENC/NVDEC pane
per bitrate. Set `[preview] enabled = true` or pass `--preview`. `--no-preview`
forces a headless run. Preview frames use latest-only mailboxes and a
low-frequency GPU-to-CPU copy; they never enter replay or block capture and
codecs.

New canonical runs write `latest.pt`, `best.pt`, configuration, validation, and
statistics directly below `training/runs`. Stop with Ctrl+C to save
`latest.pt`. Reserved CUDA validation windows are collected in memory and never
enter the training replay. `export` writes fixed-shape FP16 ONNX plus a manifest
matching the receiver's one-channel luminance residual contract.

The Console loads its enhancement model from its `/assets` static directory.
Copy the exported `model.onnx` and `manifest.json` to
`app/console/public/assets/models/latest` to deploy that checkpoint. Vite
copies the directory to the Console build, and the receiver fetches the model
only when enhancement is enabled. The fixed model resolution must match the
decoded video resolution; the current export expects 1920x1080.

The real WGC, NVENC/NVDEC, CUDA interop, driver concurrency, and browser ORT
WebGPU path require validation on the target Windows machine. Run `doctor`
first, then use `doctor --probe-codecs` to create the configured persistent
NVIDIA streams.
