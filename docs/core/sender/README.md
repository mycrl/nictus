# Native Sender Index

> This directory indexes the implementation of the reusable `nictus-core` sender crate.

## Index

| Document                              | Description                                                                        | Keywords                     |
| ------------------------------------- | ---------------------------------------------------------------------------------- | ---------------------------- |
| [Sender overview](overview.md)        | Module map, dependency direction, and public boundaries.                           | crate, modules, boundaries   |
| [SDK index](sdk/README.md)            | Process lifecycle, media sessions, and capture-backed sessions.                    | Nictus, SDK, session         |
| [Capture index](capture/README.md)    | Monitor/window WGC, system audio, runtime setup, and snapshots.                    | WGC, WASAPI, capture         |
| [Graphics index](graphics/README.md)  | Shared D3D11 device, texture ownership, and reusable slots.                        | D3D11, GPU, texture          |
| [Media](media/README.md)             | Video/audio frames, D3D11 textures, CPU buffers, and reusable texture pools.        | frame, texture, audio         |
| [Conversion index](convert/README.md) | D3D11 Video Processor and FFmpeg video/audio conversion.                           | VideoProcessor, FFmpeg, NV12 |
| [Codec index](codec/README.md)        | Frames, probing, FFmpeg encoder backends, and WebRTC adaptation.                   | codec, NVENC, QSV, H.264     |
| [RTC index](rtc/README.md)  | librtc C ABI, peer connections, tracks, channels, and ownership bridges.           | WebRTC, librtc, C ABI        |
| [Input index](input/README.md)        | Message protocol, bounded worker queue, cursor monitoring, and USB/IP HID.         | keyboard, mouse, HID         |
| [Unreal plugin](unreal.md)            | Engine-owned D3D12 capture, C ABI, shared texture ring, and game-thread callbacks. | Unreal, plugin, D3D12, C ABI |
| [Unreal Agent bridge](unreal-agent-bridge.md) | Named Pipe JSON-RPC, game launch handshake, and session signaling.          | Unreal, Agent, Named Pipe    |
