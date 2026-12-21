# Browser Render Index

> This directory indexes application-owned canvas output, WebGPU video rendering, and Web Audio playback.

## Index

| Document                            | Description                                                                     | Keywords                             |
| ----------------------------------- | ------------------------------------------------------------------------------- | ------------------------------------ |
| [Canvas output](controller.md)      | Output provider contract, frame processors, media routing, and ownership.       | canvas, controller, WebGPU           |
| [WebGPU renderer](webgpu.md)        | Video track processing, texture copy, shader pipeline, resizing, and wake lock. | WebGPU, GPUTexture, VideoFrame       |
| [Video enhancement](enhancement.md) | FidelityFX RCAS sharpening, optional color adjustment, and tuning.              | WGSL, RCAS, sharpening, vibrance, GPU |
| [Web Audio renderer](audio.md)      | Direct streaming audio playback, autoplay recovery, gain control, and cleanup.  | AudioContext, MediaStream, Web Audio |
