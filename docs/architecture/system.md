# System Overview

> Nictus separates discovery and session coordination from peer-to-peer media while keeping sending, receiving, decoding, and rendering in one native SDK.

## Read This When

Read this page to understand the boundary between `nictus-core`, Gateway, Broker, and the reference applications.

## Responsibilities

| Plane      | Main components                                  | Responsibility                                                 |
| ---------- | ------------------------------------------------ | -------------------------------------------------------------- |
| Core       | `nictus-core`                                    | Sending, receiving, decoding, rendering, statistics, and input |
| Control    | Agent, Broker, Console                           | Registration, discovery, session creation, and presence        |
| Signaling  | Gateway and application WebSocket transports     | SDP and ICE forwarding; media never crosses the Broker         |
| Reference  | `app/agent`, `app/broker`, future native Console | Composes core and Gateway without adding product services      |

## Source Map

| Area                   | Path                              |
| ---------------------- | --------------------------------- |
| Native SDK facade      | `core/src/lib.rs`                 |
| Shared session types   | `core/src/session.rs`             |
| Sender implementation  | `core/src/sender/`                |
| Receiver implementation| `core/src/receiver/`              |
| Core renderer          | `core/src/receiver/render.rs`              |
| Shared RTC bridge      | `core/src/rtc/`                   |
| Codec stack            | `core/src/codec/`                 |
| Graphics devices       | `core/src/graphics/`              |
| Agent application      | `app/agent/src/`                  |
| Broker application     | `app/broker/src/`                 |

## Design

### SDK First

`nictus-core` does not depend on Gateway, Broker, Console, or protorpc. Applications provide signaling transports and feed remote descriptions back into a sender or receiver session.

### Unified D3D11 Graphics

- One `Nictus` instance owns one D3D11 device and immediate context for sender capture, encoding, receiver decoding, and presentation.
- Sender uses WGC and FFmpeg D3D11 hardware encoders.
- Receiver uses FFmpeg D3D11VA and the D3D11 video processor with a DXGI flip-model swap chain.
- Sender capture textures and decoded textures remain distinct leases, even though they belong to the same device.

### Native Receiving

The receiver creates recvonly video/audio transceivers and the input data channel, then emits an offer. The Agent remains the answerer. FFmpeg decoders return `DecodedVideoFrame` values that retain their D3D11 texture and frame lease. `ReceiverRenderer` converts and scales the NV12 texture directly into the swap-chain back buffer without a CPU copy and presents it in aspect-preserving form.

### Media Bypasses the Broker

The Broker supplies discovery, session metadata, and ICE configuration. WebRTC media travels directly between the Agent and receiver.

## Invariants

- Core never depends on Gateway or application code.
- Gateway, Broker, and Console stay outside reusable media functionality.
- Codec remains one shared module for encoder and decoder types.
- Sender, receiver decoding, and presentation use D3D11.
- `DecodedVideoFrame` cannot outlive its decoder-owned surface lease.
- Applications own authentication, discovery policy, and process lifecycle.

## Change Checklist

```powershell
cargo clippy -p nictus-core -p nictus-agent -p nictus-broker -p nictus-gateway `
  --all-targets -- -D warnings
cargo test -p nictus-core --doc
```

## Related Documents

- [Core SDK index](../core/README.md)
- [Native SDK overview](../core/native.md)
- [Native receiver](../core/receiver.md)
- [Core renderer](../core/render.md)
