# RTC Index

> This index covers the Rust wrapper around librtc, the codec foreign-function boundary, and media ownership conversions.

## Index

| Document                                                        | Description                                                                   | Keywords                     |
| --------------------------------------------------------------- | ----------------------------------------------------------------------------- | ---------------------------- |
| [ABI, peer, and signaling](CoreSenderRtcAbiPeer.md)             | ABI checks, peer configuration, SDP/ICE futures, observers, and shutdown.     | librtc, ABI, SDP, ICE        |
| [Tracks, data channels, and media](CoreSenderRtcTracksMedia.md) | Media tracks, frame sinks, data channels, and texture ownership conversion.   | track, channel, native frame |
| [Codec C bridge](CoreSenderRtcCodecBridge.md)                   | Codec interface layouts, method tables, panic guards, and ownership transfer. | vtable, codec ABI, FFI       |
