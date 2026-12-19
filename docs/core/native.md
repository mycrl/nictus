# Native SDK Overview

> `nictus-core` is the shared Windows native SDK for WebRTC sending, receiving, decoding, and rendering.

## Source Map

| Area             | Path                       | Responsibility                                             |
| ---------------- | -------------------------- | ---------------------------------------------------------- |
| Facade           | `core/src/lib.rs`          | `Runtime`, `Nictus`, and lifecycle ownership               |
| Session contract | `core/src/session.rs`      | Session metadata, signaling, and state shared by both      |
| Sender           | `core/src/sender/`         | Capture, encoding adapter, desktop session, USB input      |
| Receiver         | `core/src/receiver/`       | Receiver session, decoder adapter, renderer host, and stats |
| Renderer         | `core/src/receiver/render/`         | D3D11 presentation, optional RTX VSR, and DXGI swap chain  |
| RTC              | `core/src/rtc/`            | Shared librtc wrapper and WebRTC C ABI                     |
| Codec            | `core/src/codec/`          | Frames, probing, encoders, and decoders                    |
| Graphics         | `core/src/graphics/`       | Shared D3D11 device, capture textures, and decoded surfaces |
| Input            | `core/src/input/`          | Shared wire protocol                                       |

## Design

- `Runtime::new()` owns process-wide librtc/log initialization; dropping the final runtime owner shuts it down. WGC capture workers manage their own WinRT apartments.
- `Nictus::create_sender_session` and `Nictus::create_desktop_sender` own the sender API.
- `Nictus::create_receiver_session` creates a headless receiver session on the shared `Graphics` device.
- `Nictus::create_receiver` adds the core D3D11 renderer to a receiver session.
- The renderer exposes optional, dynamically configurable NVIDIA RTX Video
  Super Resolution; builds without the external SDK retain the direct D3D11
  rendering path.
- Sender, receiver D3D11VA decode, and presentation share one D3D11 device.
- Codec remains one common module for both encoding and decoding.
- Applications own Gateway, discovery, signaling transport, and window event-loop startup.
