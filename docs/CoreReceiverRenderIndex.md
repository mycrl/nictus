# Browser Render Index

> This index covers application-owned canvas output, WebGPU video rendering, and Web Audio playback.

## Index

| Document                                              | Description                                                                      | Keywords                              |
| ----------------------------------------------------- | -------------------------------------------------------------------------------- | ------------------------------------- |
| [Media output](CoreReceiverRenderOutput.md)           | Output provider contract, track routing, audio/video ownership, and enhancement. | canvas, output, WebGPU                |
| [WebGPU renderer](CoreReceiverRenderWebgpu.md)        | Video track processing, texture copy, shader pipeline, resizing, and wake lock.  | WebGPU, GPUTexture, VideoFrame        |
| [Video enhancement](CoreReceiverRenderEnhancement.md) | FidelityFX RCAS sharpening, optional color adjustment, and tuning.               | WGSL, RCAS, sharpening, vibrance, GPU |
| [Web Audio renderer](CoreReceiverRenderAudio.md)      | Direct streaming audio playback, autoplay recovery, gain control, and cleanup.   | AudioContext, MediaStream, Web Audio  |
