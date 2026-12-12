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

## Build with Nictus

Use the native Rust SDK to build custom Windows capture and streaming agents. Use the TypeScript SDK to build console clients with WebRTC media, remote input, and connection statistics. The included applications demonstrate one complete way to combine those pieces, but they are not required.

See [docs/build.md](docs/build.md) for the complete Windows toolchain and build
instructions.

## Design Principles

- Keep the newest frame moving instead of accumulating old frames
- Prefer bounded queues and explicit dropping over increasing latency
- Preserve correct reference-frame dependencies and transport recovery
- Separate capture, conversion, encoding, and networking responsibilities
- Measure transport and playback behavior from the real connection

## Documentation

Start at [docs/README.md](docs/README.md) for the layered implementation
indexes and module documentation.

## License

Nictus is released under the [MIT License](LICENSE).
