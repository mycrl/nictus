# Codec Index

> This index covers frame types, runtime probing, FFmpeg decoder and encoder backends, and the adapter that exposes those codecs to WebRTC.

## Index

| Document                                                  | Description                                                                | Keywords                   |
| --------------------------------------------------------- | -------------------------------------------------------------------------- | -------------------------- |
| [Frames and probing](CoreSenderCodecFramesProbing.md)     | Media frame types, packet borrowing, backend selection, and probe caching. | frame, probe, packet, AV1  |
| [Encoder backends](CoreSenderCodecEncoderBackends.md)     | FFmpeg encoder facade, NVENC, QSV, software fallback, and D3D11 ownership. | NVENC, QSV, FFmpeg         |
| [Decoder backend](CoreSenderCodecDecoderBackends.md)      | FFmpeg D3D11VA decode, shared Graphics ownership, and texture output.      | D3D11VA, decoder, texture  |
| [WebRTC encoder adapter](CoreSenderCodecWebrtcAdapter.md) | WebRTC factory/encoder interface, keyframes, metadata, and rate updates.   | adapter, keyframe, bitrate |
