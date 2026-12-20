# Video Enhancement

> `VideoEnhancer` converts a decoded RGBA frame to one FP16 luminance tensor, runs a fixed-shape WebGPU ONNX model through an encapsulated runtime, and fuses its luminance residual back into a reusable presentation texture.

## Read This When

Read this page before implementing model acquisition, training an enhancement
model, changing the input or output tensor contract, modifying GPU packing or
residual fusion, or diagnosing the enhancement state.

## Responsibilities

- Lazily load ONNX Runtime WebGPU only after model bytes exist.
- Use the renderer-owned `GPUDevice` for both ONNX Runtime and custom compute
  work.
- Keep input and output pixels in GPU buffers without CPU readback.
- Validate the one-input, one-output FP16 model contract.
- Reuse GPU buffers, pipelines, and the output texture.
- Release ONNX tensors only after the GPU work that reads them has completed.

## Source Map

| Item                       | Path                                                    |
| -------------------------- | ------------------------------------------------------- |
| Video enhancement pipeline | `core/receiver/src/enhancement/index.ts`                 |
| ONNX runtime wrapper       | `core/receiver/src/enhancement/runtime.ts`               |
| Packing shader             | `core/receiver/src/shaders/onnx-luma.wgsl`                |
| Residual shader            | `core/receiver/src/shaders/onnx-residual.wgsl`            |
| Shader asset URLs and loader | `core/receiver/src/shaders/index.ts`                   |
| Asynchronous contract      | `core/receiver/src/render/index.ts`                      |
| Frame scheduling           | `core/receiver/src/render/direct/renderer/video/index.ts` |
| Session toggle and event   | `core/receiver/src/media/session.ts`                     |

## Design

### Model Contract

The model has exactly one input and one output:

```text
input:   float16[1, 1, H, W] or float16[1, H, W, 1]
output:  float16 with the same shape as the input
```

The single channel is normalized luminance. Core computes it from the numeric
components already present in the decoded `rgba8unorm` source texture:

```text
Y = 0.2126 * R + 0.7152 * G + 0.0722 * B
```

Input values stay in `[0, 1]`. The model output is a luminance residual in the
same normalized domain, not a complete image. Core calculates
`clamp(Y + residual, 0, 1)`, adds the luminance delta equally to all RGB
channels, and clamps each channel. The alpha component and chroma differences
come from the original decoded frame.

Both tensor shapes are row-major `H * W` bytes because they have one channel.
The fixed dimensions must exactly match the decoded video frame. A different
encoded resolution requires another model or session; it is not resized.

The model must use only WebGPU-friendly operations and must keep the final
output as a `gpu-buffer`. Unsupported operators that fall back to CPU are not
acceptable for the low-latency path even if ONNX Runtime can copy their result
back to the GPU.

### GPU Flow

```text
reusable rgba8unorm source texture
  -> compute shader packs two FP16 luminance values per u32
  -> external GPU-buffer input tensor
  -> ONNX Runtime WebGPU inference
  -> external GPU-buffer residual tensor
  -> fullscreen shader fuses residual into reusable rgba8unorm texture
  -> renderer presents the enhanced texture
```

The renderer supplies one source texture and does not call the enhancer again
until the previous result has been presented and its submitted work completed.
The enhancer also waits for its previous residual shader before disposing the
previous ONNX output tensor.

`VideoEnhancer` is one external implementation of
`AsyncFrameTextureProcessor`. The renderer knows only that each stage accepts
one texture and returns the next one. It can run other asynchronous processors
before or after this enhancer without depending on ONNX Runtime.

The application owns model storage and supplies a model URL, path, or loader
to `VideoEnhancer`. Core does not contain a trained model or a fixed application
asset path. The Console supplies `/assets/models/latest/model.onnx`, which Vite
copies from `app/console/public/assets/models/latest`.

## Implementation

`VideoEnhancer` owns the GPU image processing and calls `OnnxVideoRuntime` for
model inference. The runtime wrapper imports `onnxruntime-web/webgpu`
dynamically, passes the renderer device directly to the WebGPU execution
provider, validates the model metadata, and requests GPU-buffer output. Passing
the device in the provider options keeps ORT input and output buffers on the
same `GPUDevice` as the renderer shaders. Dynamic import keeps ORT WASM and
JavaScript out of the initial Console startup path.

The renderer requests the adapter's `shader-f16` feature when creating its
`GPUDevice`. Adapter features are not enabled on a device automatically, and
the native WebGPU execution provider requires `shader-f16` to compile its
FP16 Transpose program. The receiver's packing and fusion shaders use
`pack2x16float`/`unpack2x16float` and do not themselves require WGSL's
optional `enable f16` syntax.

`onnxruntime-web` is pinned to `1.30.0`. Version `1.31.x` has an upstream
regression where a Session created with a page-supplied `GPUDevice` binds
external `gpu-buffer` tensors with device ID zero while the Session runs on a
custom device ID. That breaks the receiver's same-device input and output
buffers with a "no data transfer registered" error. Remove the pin only after
the upstream fix is included in a published package and verified in the
browser.

The WGSL sources are separate package assets under `core/receiver/src/shaders`.
Core resolves them with static `new URL("./...wgsl", import.meta.url)`
references from the shared shader index and fetches the ONNX pair in parallel
only after model bytes exist. The application bundler emits the asset URLs;
Core does not depend on Vite-specific raw imports. The fetched source strings
are compiled into Pipelines once and are not requested per frame.

Small assets may be inlined as a `data:` URL by a bundler. The Console Vite
configuration excludes `.wgsl` files from inlining so the deployed build keeps
them as separate assets, replacing the former inline shader strings.

The Session metadata must describe one FP16 input and one FP16 output with
identical fixed shapes. Input and output names come from the metadata.

`VideoEnhancer` accepts a model URL, `URL`, or lazy loader returning
`ArrayBuffer` or `Uint8Array`. URL and loader acquisition runs only when
enhancement is first enabled. The first enable fetches the bytes, creates the
ONNX Session, and creates the GPU pipelines. Disabling bypasses the processor
without destroying those resources; enabling again resumes the existing
pipeline. An initialization failure releases partial resources so a later
enable can retry.

The compute shader uses `pack2x16float` without requiring WGSL's optional
shader-f16 type. The fusion shader uses `unpack2x16float`. A maximum of one
frame is processed at a time.

Each `VideoEnhancer.process()` owns its queue boundaries: it submits the input
packing pass, calls ONNX Runtime, then submits residual fusion and returns its
output texture. The renderer awaits that promise and passes the returned
texture to the next configured processor. Queue order remains explicit at each
external boundary because every stage runs on the renderer device queue.

An enhancer constructed without a model source raises
`VideoEnhancementUnavailableError`, reported to the application as
`unavailable`. Fetching a missing or invalid configured model reports `error`;
the original video path remains active in either case.

## Collaborators

| Collaborator             | Interaction                                             |
| ------------------------ | ------------------------------------------------------- |
| WebGPU video renderer    | Supplies source textures and presents returned textures |
| ONNX Runtime WebGPU      | Executes the validated model on the same GPU device     |
| Console stream page      | Toggles enhancement and displays its state              |
| Training/export pipeline | Must produce a model matching the tensor contract       |

## Invariants and Failure Handling

- Core never copies a steady-state frame through CPU memory.
- ORT and custom shaders use the same `GPUDevice`.
- The model has one FP16 luminance input and one same-shape residual output.
- Input dimensions match the decoded frame; no implicit scaling or tiling is
  performed.
- A missing model source reports `unavailable`; a failed fetch, invalid model
  metadata, or runtime inference failure reports `error`.
- Any initialization or processing failure falls back to original frames
  without closing the media session.
- A pending inference result is discarded after enhancement is disabled or the
  video track generation changes.
- Model files remain application assets; core only consumes the configured
  bytes or URL.

## Change Checklist

```powershell
yarn workspace @nictus/core typecheck
yarn build:console
```

Shader compilation, ONNX operator placement, GPU tensor compatibility, and
visual output require browser validation by the user once model bytes exist.

## Related Documents

- [WebGPU renderer](webgpu.md)
- [Canvas output controller](controller.md)
- [Browser MediaSession](../sdk/session.md)
