# Nictus Core bindings

The native sender library is `nictus-core.dll`. It exposes the stable C ABI in
`include/nictus/core.h`.

Engine packages:

- `unreal/NictusCore.uplugin`
- `unity/package.json` (`com.nictus.core`)

Both packages import the same C ABI. The engine adapters own the D3D12 shared
texture ring, engine frame synchronization, game-thread/main-thread event
dispatch, and native runtime staging.

Core remains a D3D11 conversion and encoding pipeline. D3D12 engine resources
are copied into shared BGRA8 resources, opened by Core through D3D11, converted
to NV12, and encoded by the existing NVENC/QSV/software backends.

The gateway package is separate. The application composes Gateway control-plane
events with Core media sessions and maps the two public signaling JSON shapes at
the application boundary. Core does not depend on gateway serialization types.
