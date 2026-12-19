# Core SDK Index

> This directory indexes the reusable native `nictus-core` SDK.

## Index

| Document                         | Description                                                                         | Keywords                          |
| -------------------------------- | ----------------------------------------------------------------------------------- | --------------------------------- |
| [Native SDK overview](native.md) | Crate layout, shared modules, `Nictus`, sender, receiver, and rendering boundaries. | core, Nictus, modules, boundaries |
| [Native sender](sender/README.md) | Desktop capture, D3D11 conversion, encoding, sender sessions, and USB/IP input.     | sender, WGC, NVENC, D3D11         |
| [Native receiver](receiver.md)    | D3D11VA decoding, receiver sessions, statistics, input, and decoded-frame ownership. | receiver, D3D11VA, WebRTC, stats  |
| [Core renderer](render.md)        | Core-owned D3D11 video-processor presentation and software upload.                  | D3D11, NV12, video processor      |
| [RTC transport](sender/streamer/README.md) | Shared librtc bridge, peer connections, tracks, data channels, codecs, and C ABI.   | WebRTC, librtc, ABI               |
| [Codec stack](sender/codec/README.md)      | Common frames, probing, FFmpeg encoders, and D3D11VA/software decoders.             | H.264, HEVC, AV1, FFmpeg          |
| [Graphics](sender/hal/README.md)           | Shared D3D11 device, capture and decoded textures, and FFmpeg handoff.              | D3D11, texture, frame lease       |
| [Conversion](sender/convert/README.md)     | D3D11 VideoProcessor video conversion and FFmpeg audio resampling.                  | VideoProcessor, swresample        |
| [Input protocol](sender/input/README.md)   | Keyboard, mouse, and host-cursor wire types plus sender-side injection.             | MessagePack, input protocol       |
