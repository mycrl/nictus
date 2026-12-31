# Native Sender Index

> This index covers the implementation of the reusable `nictus-core` sender crate.

## Index

| Document                                              | Description                                                                        | Keywords                     |
| ----------------------------------------------------- | ---------------------------------------------------------------------------------- | ---------------------------- |
| [Sender overview](CoreSenderOverview.md)              | Module map, dependency direction, and public boundaries.                           | crate, modules, boundaries   |
| [SDK index](CoreSenderSdkIndex.md)                    | Process lifecycle, media sessions, and capture-backed sessions.                    | Nictus, SDK, session         |
| [Capture index](CoreSenderCaptureIndex.md)            | Monitor/window WGC, system audio, runtime setup, and snapshots.                    | WGC, WASAPI, capture         |
| [Graphics index](CoreSenderGraphicsIndex.md)          | Shared D3D11 device, texture ownership, and reusable slots.                        | D3D11, GPU, texture          |
| [Media](CoreSenderMediaIndex.md)                      | Video/audio frames, D3D11 textures, CPU buffers, and reusable texture pools.       | frame, texture, audio        |
| [Conversion index](CoreSenderConvertIndex.md)         | D3D11 Video Processor and FFmpeg video/audio conversion.                           | VideoProcessor, FFmpeg, NV12 |
| [Codec index](CoreSenderCodecIndex.md)                | Frames, probing, FFmpeg encoder backends, and WebRTC adaptation.                   | codec, NVENC, QSV, H.264     |
| [RTC index](CoreSenderRtcIndex.md)                    | librtc C ABI, peer connections, tracks, channels, and ownership bridges.           | WebRTC, librtc, C ABI        |
| [Input index](CoreSenderInputIndex.md)                | Message protocol, bounded worker queue, cursor monitoring, and USB/IP HID.         | keyboard, mouse, HID         |
| [Unreal plugin](CoreSenderUnreal.md)                  | Engine-owned D3D12 capture, C ABI, shared texture ring, and game-thread callbacks. | Unreal, plugin, D3D12, C ABI |
| [Unreal Agent bridge](CoreSenderUnrealAgentBridge.md) | Standalone bridge Plugin, Named Pipe handshake, and session signaling.             | Unreal, Agent, Named Pipe    |
