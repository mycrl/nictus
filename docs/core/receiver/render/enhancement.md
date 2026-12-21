# Video Enhancement

> `VideoEnhancer` is a built-in `AsyncFrameTextureProcessor` that sharpens luminance and enhances color in one WebGPU render pass on a reusable `rgba8unorm` texture.

## Read This When

Read this page before changing the enhancement algorithm, shader parameters,
the public `VideoEnhancerOptions` contract, or the enhancer's GPU resource
lifecycle.

## Responsibilities

- Lazily load the receiver's enhancement WGSL asset.
- Use the renderer-owned `GPUDevice` and its queue.
- Sharpen perceptual luminance without creating colored edge fringes.
- Suppress low-amplitude codec noise and bound sharpening halos.
- Enhance muted colors with less clipping than uniform saturation alone.
- Reuse the output texture, sampler, pipeline, uniform buffer, and bind group.
- Return commands already submitted so later processors and presentation keep
  queue order.

## Source Map

| Item                         | Path                                                      |
| ---------------------------- | --------------------------------------------------------- |
| Video enhancer               | `core/receiver/src/enhancement/index.ts`                  |
| Enhancement shader           | `core/receiver/src/shaders/enhancement.wgsl`              |
| Shader asset URLs and loader | `core/receiver/src/shaders/index.ts`                      |
| Asynchronous contract        | `core/receiver/src/render/index.ts`                       |
| Frame scheduling             | `core/receiver/src/render/direct/renderer/video/index.ts` |
| Session toggle and event     | `core/receiver/src/media/session.ts`                      |

## Design

### Why This Algorithm

The target is compressed game video at full display resolution, not image
upscaling or generative restoration. The selected approach is a luminance
unsharp mask with a noise dead zone and bounded output delta, followed by a
luminance-preserving color adjustment.

The alternatives have worse tradeoffs for this path:

- A two-pass separable Gaussian blur has predictable quality, but doubles the
  full-resolution texture bandwidth and requires another intermediate texture.
- Independent RGB unsharpening is simple, but amplifies chroma compression
  noise and creates colored fringes around sharp luminance edges.
- A heavy learned or edge-directed filter can reconstruct detail, but its
  compute and model/transmission costs dominate the low-latency receiver path.
- Contrast-adaptive sharpening is useful for upscaling, but the decoded frame
  is already at its presentation resolution and does not need resampling.

Four bilinear samples at half-texel diagonal offsets reconstruct a separable
3x3 Gaussian kernel `[1, 2, 1] / 4` with only four fetches. Including the
center fetch needed for the high-pass signal, the complete pass uses five
texture samples and one texture write per output pixel.

### Luminance Sharpening

The shader converts the center and blurred samples to Rec.709 luminance,
calculates `detail = center_luma - blurred_luma`, removes the configured noise
threshold, scales the remaining detail, and applies one scalar delta to all
three RGB channels.

This preserves the original chroma differences. The maximum absolute
luminance delta is `0.08`, about 20 levels in an 8-bit frame, which prevents
the strongest unsharp-mask halos at hard contrast edges. Alpha is copied
unchanged.

### Color Enhancement

Color processing uses two knobs:

- `saturation` applies a uniform chroma multiplier.
- `vibrance` adds extra chroma in inverse proportion to the pixel's current
  HSV-style relative saturation.

The two factors are multiplied and applied around Rec.709 luminance, so the
color boost does not substantially change perceived brightness. Increasing
vibrance therefore affects muted game scenery more than an already saturated
UI highlight and reduces clipping in vivid areas.

Both sharpening and color adjustment operate in the display-encoded domain
already stored in the decoded `rgba8unorm` texture. Avoiding linear-light
conversion removes six sRGB transfer evaluations per pixel, and perceptual
edge contrast is appropriate for compressed display video. This is an
enhancement filter rather than a physically calibrated color grader.

### Ordered Processor Chain

`VideoEnhancer` implements `AsyncFrameTextureProcessor`, so it participates in
the same dynamically enabled chain as external asynchronous processors.
`process()` submits its own one-pass command buffer and returns its reusable
output texture. The renderer then passes that texture to the next processor or
its presentation shader. Because every submission targets the same queue,
several processors can remain independent while their GPU order is explicit.

The shader path has no CPU readback, GPU-buffer tensor packing, inference
session, or per-frame `onSubmittedWorkDone()` wait. The renderer's existing
single-frame-in-flight policy still drops decoded frames while the full
processor chain and presentation are completing.

## Implementation

`VideoEnhancer.initialize(device)` fetches the single WGSL asset, creates the
render pipeline, linear clamp-to-edge sampler, and 32-byte uniform buffer, and
checks WebGPU validation errors. The resource allocation is lazy: the first
call to `MediaSessionMedia.setVideoEnhancementEnabled(true)` initializes the
configured processor chain. Disabling switches the renderer back to its
original source texture without destroying the enhancer. Enabling again
reuses the pipeline.

`VideoEnhancer.process(source)` creates or resizes its `rgba8unorm` output
texture when the decoded resolution changes. It caches the source view and
bind group while the renderer reuses that source texture, and writes the
uniform buffer only when the source dimensions change. A fullscreen triangle
then reads the source and writes the enhanced texture. The output texture is
owned by the enhancer and borrowed by the renderer for presentation.

The public tuning values are:

| Option           | Range     | Default | Effect                                      |
| ---------------- | --------- | ------- | ------------------------------------------- |
| `sharpness`      | `0..1`    | `0.35`  | Luminance high-pass strength                |
| `noiseThreshold` | `0..0.25` | `0.015` | Dead zone for low-amplitude detail/noise    |
| `saturation`     | `0..2`    | `1.05`  | Uniform chroma multiplier; `1` is unchanged |
| `vibrance`       | `0..1`    | `0.12`  | Extra boost focused on muted colors         |

The defaults are conservative for low-bitrate streams. Raising sharpness can
make codec blocking and ringing more visible even though true edges become
clearer. Because the filter cannot distinguish missing detail from compression
noise, applications should tune these values against representative content
and bitrates.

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
- Sharpening changes luminance only and preserves source chroma relationships
  apart from the explicit color adjustment.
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
on the target GPU/browser. Check sharpening halos, text edges, low-bitrate
blocking, skin tones, and already saturated UI colors before changing the
defaults.

## Related Documents

- [WebGPU renderer](webgpu.md)
- [Canvas output controller](controller.md)
- [Browser MediaSession](../sdk/session.md)
