# Native SDK Index

> This index covers the public native SDK entry points and session composition.

## Index

| Document                                                       | Description                                                                 | Keywords                 |
| -------------------------------------------------------------- | --------------------------------------------------------------------------- | ------------------------ |
| [Instance and lifecycle](CoreSenderSdkInstanceAndLifecycle.md) | Initialization, shutdown, adapter selection, and shared Graphics ownership. | initialize, adapter, GPU |
| [MediaSession](CoreSenderSdkMediaSession.md)                   | Source-agnostic tracks, signaling, input channels, and state transitions.   | signaling, offer, answer |
| [Capture media session](CoreSenderSdkCaptureSession.md)        | Attaching WGC monitor/window video, system audio, and input to a session.   | capture, window, input   |

## Recommended Read Order

1. Read `instance-and-lifecycle.md` to understand process and GPU ownership.
2. Read `media-session.md` for the WebRTC session contract.
3. Read `capture-session.md` when using monitor or window capture.
