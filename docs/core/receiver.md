# Native Receiver

> `ReceiverSession` consumes WebRTC video/audio, decodes video through FFmpeg, and exposes typed frames and statistics.

## Source Map

| Item                   | Path                                   |
| ---------------------- | -------------------------------------- |
| High-level receiver    | `core/src/receiver/mod.rs`          |
| Receiver session       | `core/src/receiver/session.rs`         |
| Decoder WebRTC adapter | `core/src/receiver/decoder_adapter.rs` |
| Statistics             | `core/src/receiver/stats.rs`           |
| Audio playback         | `core/src/receiver/audio.rs`           |
| Remote input control   | `core/src/receiver/input.rs`           |
| FFmpeg decoders        | `core/src/codec/decoder.rs`            |
| Renderer               | `core/src/receiver/render.rs`                   |
| Enhancement            | `core/src/receiver/render/enhancement.rs` |
| RTX VSR stage          | `core/src/receiver/render/rtx_video.rs` |

## Design

- The receiver is the WebRTC offerer and creates recvonly video/audio transceivers plus the `input` data channel.
- `Nictus::create_receiver_session` exposes the headless session; `Nictus::create_receiver` composes it with the core D3D11 renderer.
- `Nictus::create_receiver` also owns decoded audio playback, remote keyboard and
  mouse control, pointer capture, and window-event handling.
- FFmpeg D3D11VA is preferred when a shared `ID3D11Device` is supplied; software I420 is the fallback.
- `ReceiverSessionError` covers transport, signaling, decoder, and statistics failures; the high-level `ReceiverError` adds `RenderError`.
- `DecodedVideoFrame` contains the common cloneable `Texture`; decoder-private storage retains both its D3D11 resource and FFmpeg frame lease until the renderer or another consumer releases the final clone.
- The core `Receiver` installs the renderer callback, requests redraws, and exposes resize/render methods.
- The high-level receiver exposes the renderer's runtime video-enhancement
  configuration. Enhancement uses the same shared D3D11 device as decoding and
  D3D11 presentation while remaining optional and dynamically switchable.
- Applications create the native window but forward winit `WindowEvent` and
  `DeviceEvent` values into `Receiver::handle_window_event` and
  `Receiver::handle_device_event`. Core handles resize, redraw, focus, keyboard,
  mouse, wheel, absolute/relative pointer modes, and host-cursor lock state.
- `Receiver::set_audio_enabled` toggles decoded PCM playback without
  renegotiating the session. Playback uses the default Windows output endpoint;
  missing devices are reported through `AudioPlaybackState::Unavailable`.
- `Receiver::set_control_enabled` gates remote input. Disabling control, losing
  focus, closing the window, or calling `Receiver::shutdown` releases held keys
  and mouse buttons and restores the local pointer.
- Statistics are sampled from WebRTC and normalized into one-second bitrate/FPS metrics.
