# Codec Index

> This directory indexes frame types, runtime probing, FFmpeg encoder backends, and the adapter that exposes those backends to WebRTC.

## Index

| Document                                    | Description                                                                | Keywords                   |
| ------------------------------------------- | -------------------------------------------------------------------------- | -------------------------- |
| [Frames and probing](frames-probing.md)     | Media frame types, packet borrowing, backend selection, and probe caching. | frame, probe, packet, AV1  |
| [Encoder backends](encoder-backends.md)     | FFmpeg encoder facade, NVENC, QSV, software fallback, and D3D11 ownership. | NVENC, QSV, FFmpeg         |
| [WebRTC encoder adapter](webrtc-adapter.md) | WebRTC factory/encoder interface, keyframes, metadata, and rate updates.   | adapter, keyframe, bitrate |
