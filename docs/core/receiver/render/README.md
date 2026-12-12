# Browser Render Index

> This directory indexes presentation backend selection, direct WebGPU rendering, and native video fallback.

## Index

| Document                        | Description                                                                        | Keywords                       |
| ------------------------------- | ---------------------------------------------------------------------------------- | ------------------------------ |
| [Backend selection](backend.md) | Output provider contract, `auto` fallback, frame processors, audio, and ownership. | auto, canvas, video            |
| [WebGPU renderer](webgpu.md)    | Track processing, texture copy, shader pipeline, resizing, wake lock, and cleanup. | WebGPU, GPUTexture, VideoFrame |
| [Video fallback](video.md)      | Native `<video>` binding, audio behavior, and input geometry.                      | video, fallback, autoplay      |
