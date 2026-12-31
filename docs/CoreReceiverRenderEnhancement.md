# Video Enhancement

> `VideoEnhancer` is a built-in `AsyncFrameTextureProcessor` that runs AMD
> FidelityFX Robust Contrast Adaptive Sharpening (RCAS) in one WebGPU render
> pass, with an optional Nictus color adjustment after it.

## Read This When

Read this page before changing the enhancement algorithm, shader parameters,
the public `VideoEnhancerOptions` contract, or the enhancer's GPU resource
lifecycle.

## Responsibilities

- Lazily load the receiver's RCAS WGSL asset.
- Use the renderer-owned `GPUDevice` and its queue.
- Apply FidelityFX RCAS with its five-tap cross filter and built-in noise gate.
- Preserve alpha and avoid clipping by solving the local negative lobe limit.
- Optionally apply Nictus saturation and vibrance after RCAS.
- Reuse the output texture, pipeline, uniform buffer, and bind group.
- Return commands already submitted so later processors and presentation keep
  queue order.

## Source Map

| Item                         | Path                                                      |
| ---------------------------- | --------------------------------------------------------- |
| Video enhancer               | `core/receiver/src/output/video/enhancement.ts`           |
| Enhancement shader           | `core/receiver/src/output/video/shaders/enhancement.wgsl` |
| Shader asset URLs and loader | `core/receiver/src/output/video/shaders/index.ts`         |
| Asynchronous contract        | `core/receiver/src/render/index.ts`                       |
| Frame scheduling             | `core/receiver/src/output/video/renderer.ts`              |
| Session toggle and event     | `core/receiver/src/session/session.ts`                    |

## Design

### Why RCAS

RCAS is the sharpen-only stage used after FidelityFX EASU spatial scaling. It
is an evolution of AMD's Contrast Adaptive Sharpening that solves for the
maximum negative lobe weight that does not clip the current local color range.
It also includes a high-frequency noise detector that reduces sharpening where
oscillation looks like grain or codec noise.

The port is based on the `FsrRcasF` path in the
[FidelityFX SDK](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK),
including its `FSR_RCAS_DENOISE` path. The upstream implementation is MIT
licensed. The complete applicable notice is retained in `enhancement.wgsl`.

Nictus does not implement EASU in this stage. The receiver enhancer is a
same-resolution filter, so RCAS receives the decoded texture directly. The
presentation pass continues to fit that texture to the canvas viewport.

### RCAS

RCAS reads the center pixel and its north, west, east, and south neighbors with
exact texel fetches:

```text
    b
  d e f
    h
```

Its negative lobe produces the equivalent cross filter:

```text
    w
  w 1 w
    w

output = (w * (b + d + f + h) + e) / (4 * w + 1)
```

Instead of applying a fixed weight, the shader:

1. Computes the minimum and maximum color values around the center.
2. Solves the positive and negative clipping limits for each channel.
3. Chooses the negative lobe that maximizes sharpening without forcing values
   outside the available range.
4. Limits the lobe magnitude to RCAS's `0.1875` maximum.
5. Uses the cross-shaped high-frequency detector to reduce the lobe on likely
   noise.
6. Applies the RCAS scale and resolves the five-tap cross.

The shader uses FidelityFX's quick `G + 0.5 * (R + B)` doubled-luminance
approximation for the noise detector. Input remains in the display-encoded
`rgba8unorm` domain produced by WebGPU video decoding. No intermediate color
conversion is required by RCAS.

The port follows FidelityFX's medium-precision reciprocal approximation in the
noise detector and final resolve. The separate clipping equations use exact
reciprocals. FidelityFX can produce an undefined zero denominator on uniformly
white or black pixels; the WGSL port maps that numerical edge case to zero so
the original color remains stable instead of producing `NaN`.

### Sharpness Mapping

FidelityFX exposes an application sharpness value in `[0, 1]` and remaps it to
RCAS stops before calling `FsrRcasCon`:

```text
stops  = 2 - 2 * sharpness
scale  = exp2(-stops)
```

The uniform buffer carries this final scale. `sharpness = 1` selects maximum
RCAS strength. `sharpness = 0` selects the minimum FidelityFX strength, which
is not a no-op. Bypass enhancement through
`MediaSessionMedia.setVideoEnhancementEnabled(false)`.

### Optional Color Adjustment

RCAS ends before the color stage. Nictus then optionally applies:

- `saturation`: uniform chroma multiplier.
- `vibrance`: extra chroma in inverse proportion to current relative
  saturation.

This adjustment is not part of AMD RCAS. It operates around Rec.709 luminance
so the color boost does not substantially change perceived brightness. The
final RGB result is clamped to `[0, 1]`; alpha comes from the center texel
unchanged.

### Ordered Processor Chain

`VideoEnhancer` implements `AsyncFrameTextureProcessor`, so it participates in
the same dynamically enabled chain as external asynchronous processors.
`process()` submits its own one-pass command buffer and returns its reusable
output texture. The renderer then passes that texture to the next processor or
its presentation shader. Because every submission targets the same queue,
several processors can remain independent while their GPU order is explicit.

The shader path has no CPU readback, inference session, or per-frame
`onSubmittedWorkDone()` wait. The renderer's existing single-frame-in-flight
policy still drops decoded frames while the full processor chain and
presentation are completing.

## Implementation

`VideoEnhancer.initialize(device)` fetches the single WGSL asset, creates the
render pipeline and 16-byte uniform buffer, writes the immutable tuning
values, and checks WebGPU validation errors. The resource allocation is lazy:
the first call to `MediaSessionMedia.setVideoEnhancementEnabled(true)`
initializes the configured processor chain. Disabling switches the renderer
back to its original source texture without destroying the enhancer. Enabling
again reuses the pipeline.

`VideoEnhancer.process(source)` creates or resizes its `rgba8unorm` output
texture when the decoded resolution changes. It caches the source view and
bind group while the renderer reuses that source texture. A fullscreen
triangle reads exact source texels and writes the enhanced texture. The output
texture is owned by the enhancer and borrowed by the renderer for presentation.

The public tuning values are:

| Option       | Range | Default | Effect                                            |
| ------------ | ----- | ------- | ------------------------------------------------- |
| `sharpness`  | `0..1` | `0.35` | FidelityFX RCAS sharpness parameter               |
| `saturation` | `0..2` | `1.05`  | Color-stage chroma multiplier; `1` is unchanged   |
| `vibrance`   | `0..1` | `0.12`  | Color-stage boost focused on muted colors         |

`noiseThreshold` was removed because RCAS uses its own built-in noise
detector. Mapping the former parameter onto that detector would not be a
faithful FidelityFX port.

Initialization and shader loading happen only after the user enables
enhancement. A fetch or GPU validation failure releases partial resources and
follows the renderer's normal `unavailable`/`error` fallback: original frames
remain active and the media session stays open.

## Collaborators

| Collaborator              | Interaction                                                    |
| ------------------------- | -------------------------------------------------------------- |
| WebGPU video renderer     | Supplies source textures and presents returned textures        |
| Async processor chain     | Runs the enhancer in configured order with other processors    |
| Console stream page       | Toggles enhancement and displays its state                     |
| Application configuration | May provide `VideoEnhancerOptions` when constructing the stage |

## Invariants and Failure Handling

- Core never copies a steady-state enhancement frame through CPU memory.
- The enhancer uses the renderer's `GPUDevice` and never creates a device.
- RCAS uses exact source texel fetches and passes alpha from the center texel.
- The optional Nictus color adjustment remains visibly separate from the AMD
  RCAS stage in the shader.
- The output texture matches the decoded source dimensions and format.
- The shader loads only when enhancement is first enabled.
- Disabling bypasses an enabled processor and prevents an in-flight result
  from being presented after the generation changes.
- Any initialization or processing failure falls back to original frames
  without closing the media session.
- Disposal releases every GPU resource and is safe after partial
  initialization or repeated calls.

## Change Checklist

```powershell
yarn workspace @nictus/core typecheck
yarn build:console
```

Shader compilation and visual output require browser validation by the user
on the target GPU/browser. Compare the RCAS result against the previous
unsharp implementation on text, detailed edges, low-bitrate blocking, and UI
details before changing its defaults.

## Related Documents

- [WebGPU renderer](CoreReceiverRenderWebgpu.md)
- [Media output service](CoreReceiverRenderOutput.md)
- [Browser MediaSession](CoreReceiverSdkSession.md)
