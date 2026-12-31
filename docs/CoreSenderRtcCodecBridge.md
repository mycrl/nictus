# Codec C Bridge

> The codec bridge exposes Rust encoder and decoder traits to librtc through versioned C interface structs and static method tables while containing panics and unsafe ownership at the boundary.

## Read This When

Read this page before changing codec interface layouts, method ordering, factory ownership, encoded-image release, or native codec callback behavior.

## Responsibilities

- Convert Rust codec traits into C-compatible interface objects.
- Validate ABI version, method pointers, and contexts.
- Marshal SDP formats, settings, frames, images, rate control, and release calls.
- Prevent Rust panics from unwinding into C++.
- Transfer factory/encoder ownership to the peer connection.

## Source Map

| Item                    | Path                                       |
| ----------------------- | ------------------------------------------ |
| Rust trait definitions  | `core/sender/src/rtc/codec/mod.rs`    |
| C bridge implementation | `core/sender/src/rtc/codec/bridge.rs` |
| Codec C declarations    | `core/sender/cxx/rtc.h`                    |
| Concrete WebRTC adapter | `core/sender/src/session/encoder.rs`       |

## Design

### Interface Layout

Each codec interface begins with:

```text
uint32_t abi_version
uint32_t reserved
const Methods *methods
void *context
```

`context` points back to the complete Rust handle containing both the public C header and the boxed trait object. C++ never frees the Rust allocation directly; it calls the `destroy` method.

### Static Method Tables

Factory and encoder method tables are static function-pointer structures. Encoder calls are backed by a `Mutex<Box<dyn IVideoEncoder>>` so the C caller sees one stable interface while Rust owns the concrete encoder.

Decoder interfaces use the same structure even though the SDK currently provides no concrete decoder implementation.

### Panic Containment

Every method table entry routes through `IBridgeStatus::guard`. A Rust panic becomes `ICodecStatusInternal`, which is valid C status data but does not unwind across the FFI boundary.

## Implementation

### Factory Creation

`IEncoderFactoryHandle::create`:

1. Allocates a boxed handle containing the interface and boxed Rust factory.
2. Sets the ABI version.
3. Points `methods` to the static factory table.
4. Sets `context` to the handle address.
5. Returns a pointer that librtc owns.

During `rtc_create_peer_connection_with_codecs`, ownership of every non-null factory transfers to librtc. librtc destroys the interface before returning, including on peer creation failure.

### Factory Methods

- `get_supported_formats`: writes SDP codec name, profile, parameters, and scalar formats.
- `query_codec_support`: reads the requested format and scalability mode.
- `create`: allocates the encoder interface and transfers it to librtc.
- `destroy`: drops the boxed Rust factory.

### Encoder Methods

| Method               | Bridge behavior                                          |
| -------------------- | -------------------------------------------------------- |
| `get_encoder_info`   | Copies implementation and alignment metadata             |
| `init`               | Converts settings/options and initializes Rust backend   |
| `encode`             | Converts C frame, requested types, and output timestamps |
| `next_encoded_image` | Writes owned encoded bytes and metadata                  |
| `free_encoded_image` | Releases bytes allocated for C                           |
| `set_rates`          | Copies target/min/max bitrate and FPS                    |
| `release`            | Releases backend resources while keeping interface valid |
| `destroy`            | Drops the complete encoder interface                     |

### Error Mapping

Rust codec errors map to stable C status values:

```text
InvalidArgument
Unsupported
ResourceExhausted
Internal
Pending
Ok
```

The concrete WebRTC adapter maps FFmpeg errors into those categories.

## Collaborators

| Collaborator      | Interaction                                           |
| ----------------- | ----------------------------------------------------- |
| librtc            | Calls C method tables and owns transferred interfaces |
| `adapter`         | Implements the Rust codec traits                      |
| `codec::encoder`  | Owns real FFmpeg resources                            |
| `rtc::media` | Converts frames between Rust and C layouts            |

## Invariants and Failure Handling

- Struct layout and method order are ABI.
- `abi_version` is checked on every interface.
- Rust objects are destroyed only through method-table `destroy`.
- Ownership transfer to librtc must be documented at each create call.
- Encoded bytes remain valid until `free_encoded_image`.
- Decoder or factory method changes update `rtc.h` and both ABI constants.
- No panic may unwind into C++.

## Change Checklist

```powershell
cargo build -p nictus-agent
cargo clippy -p nictus-core --all-targets -- -D warnings
cargo test -p nictus-core --doc
```

Any `rtc.h` layout or semantic change requires rebuilding native librtc and the Gateway native bridge when exposed there.

## Related Documents

- [WebRTC encoder adapter](CoreSenderCodecWebrtcAdapter.md)
- [ABI, peer, and signaling](CoreSenderRtcAbiPeer.md)
- [Tracks, channels, and media](CoreSenderRtcTracksMedia.md)
