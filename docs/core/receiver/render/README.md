# Browser Render Index

> This directory indexes application-owned canvas output, WebGPU video rendering, and Web Audio playback.

## Index

| Document                            | Description                                                                     | Keywords                             |
| ----------------------------------- | ------------------------------------------------------------------------------- | ------------------------------------ |
| [Media output](output.md)           | Output provider contract, track routing, audio/video ownership, and enhancement. | canvas, output, WebGPU               |
| [WebGPU renderer](webgpu.md)        | Video track processing, texture copy, shader pipeline, resizing, and wake lock. | WebGPU, GPUTexture, VideoFrame       |
| [Video enhancement](enhancement.md) | FidelityFX RCAS sharpening, optional color adjustment, and tuning.              | WGSL, RCAS, sharpening, vibrance, GPU |
| [Web Audio renderer](audio.md)      | Direct streaming audio playback, autoplay recovery, gain control, and cleanup.  | AudioContext, MediaStream, Web Audio |
