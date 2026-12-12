# Architecture Index

> This directory indexes only cross-module design and end-to-end behavior.

## Index

| Document                                | Description                                                                    | Keywords                       |
| --------------------------------------- | ------------------------------------------------------------------------------ | ------------------------------ |
| [System overview](system.md)            | Control, signaling, media, and input planes and their boundaries.              | layers, boundaries, components |
| [End-to-end flows](flows.md)            | Registration, session creation, video, audio, input, statistics, and shutdown. | data flow, sequence, WebRTC    |
| [Lifecycle and threading](lifecycle.md) | SDK initialization, session ownership, worker threads, and teardown order.     | lifecycle, thread, shutdown    |

## Recommended Read Order

1. New to the project: read `system.md`.
2. Tracing one session: read `flows.md`.
3. Changing resources, threads, reconnects, or ABI behavior: read `lifecycle.md`.
