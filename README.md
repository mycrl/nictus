<!--lint disable no-literal-urls-->
<div align="center">
    <h1>Nictus</h1>
</div>
<br/>
<div align="center">
    <strong>A low-latency desktop streaming SDK implemented in Rust</strong>
    <p>Capture Windows desktops, stream media to consoles over WebRTC, and build your own real-time applications.</p>
</div>
<div align="center">
    <img src="https://img.shields.io/badge/implementation-Rust-orange?style=flat-square"/>
    <img src="https://img.shields.io/badge/architecture-SDK--first-blue?style=flat-square"/>
    <img src="https://img.shields.io/github/license/mycrl/Nictus?style=flat-square"/>
    <img src="https://img.shields.io/github/stars/mycrl/Nictus?style=flat-square"/>
</div>

---

Nictus is a low-latency Windows desktop streaming system built for cloud gaming and remote desktop scenarios. It captures the desktop and system audio, transports them to a console over WebRTC, and sends mouse and keyboard input back to the agent.

At its core, Nictus is an SDK. Applications can integrate the native Rust SDK and console SDK to build their own streaming products, while the included broker, agent, renderer, and protocol services serve as complete reference implementations.

The project focuses on making the latest frame visible as soon as possible rather than trading responsiveness for a large playback buffer. It combines a low-latency media pipeline with congestion-aware WebRTC transport and console-side buffering controls.

## Highlights

- SDK-first architecture for building custom streaming applications
- Console-based streaming without client-side plugins or native viewers
- Windows Graphics Capture for desktop frames
- WASAPI loopback capture for system audio
- H.264 and AV1 streaming paths
- Shared-device GPU frame processing and hardware encoder integration
- WebRTC media, signaling, retransmission, congestion control, and input transport
- Adaptive console jitter-buffer control for changing network conditions
- Real-time latency, frame, network, and input statistics

## Architecture

Nictus separates the central console-facing service from the machines that capture and stream media.

```text
Console
  <-> Broker
        <-> Agent
              -> Windows Graphics Capture
              -> GPU frame copy
              -> WebRTC video track
              -> GPU BGRA/RGBA to NV12 + low-latency encoder
              -> WebRTC
```

The broker serves the console application and coordinates sessions. Each agent registers its capabilities, captures its local desktop and audio, and runs the media session. Media and console input flow through WebRTC, while previews and static resources are served over HTTP.

The native SDK is centered on Rust and provides the capture orchestration, codec bridge, WebRTC session management, signaling, and input primitives. Applications can use these APIs to create their own agents, session managers, capture applications, and client experiences without adopting the included broker or renderer UI.

The TypeScript SDK builds on the console-facing protocol and exposes higher-level streaming, media, input, signaling integration, and statistics APIs. Both SDKs are designed so application lifecycle, discovery, UI, storage, authentication, and business logic remain owned by the integrating application.

## Build with Nictus

Use the native Rust SDK to build custom Windows capture and streaming agents. Use the TypeScript SDK to build console clients with WebRTC media, remote input, and connection statistics. The included applications demonstrate one complete way to combine those pieces, but they are not required.

See [BUILD.md](BUILD.md) for the complete Windows toolchain and build instructions.

## Design Principles

- Keep the newest frame moving instead of accumulating old frames
- Prefer bounded queues and explicit dropping over increasing latency
- Preserve correct reference-frame dependencies and transport recovery
- Separate capture, conversion, encoding, and networking responsibilities
- Measure transport and playback behavior from the real connection

## License

Nictus is released under the [MIT License](LICENSE).
