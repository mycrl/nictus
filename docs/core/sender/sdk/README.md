# Native SDK Index

> This directory indexes the public native SDK entry points and session composition.

## Index

| Document                                            | Description                                                                 | Keywords                 |
| --------------------------------------------------- | --------------------------------------------------------------------------- | ------------------------ |
| [Instance and lifecycle](instance-and-lifecycle.md) | Runtime ownership, adapter selection, and shared Graphics ownership.        | runtime, adapter, GPU    |
| [SenderSession](sender-session.md)                   | Source-agnostic tracks, signaling, input channels, and state transitions.   | signaling, offer, answer |
| [Desktop sender](desktop-session.md)                | Attaching WGC video, system audio, and input to one core session.           | desktop, capture, input  |

## Recommended Read Order

1. Read `instance-and-lifecycle.md` to understand process and GPU ownership.
2. Read `sender-session.md` for the WebRTC session contract.
3. Read `desktop-session.md` when using the included Windows desktop source.
