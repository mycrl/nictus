# Nictus Core for Unreal Engine

`NictusCore` is the Windows x64 sender media Plugin for Unreal Engine 5.

It owns WebRTC sessions, FFmpeg encoding, shared D3D12 texture ingestion, audio
submission, signaling callbacks, and remote input callbacks. It does not depend
on `NictusGateway`.

## Agent composition

Use `NictusGateway` for the control plane and `NictusCore` for media:

- Gateway `SessionOpened` creates an `FNictusCoreSession`.
- Core `Signal` events call Gateway `SendSignal`.
- Gateway `SessionSignal` events call `ReceiveSignal`.
- Gateway `SessionClosed` calls `Close`.

Gateway and Core deliberately own separate signaling types. The application
maps their JSON fields at this boundary; the Plugin does not depend on gateway
type definitions.

## Runtime

Create one runtime on the adapter used by the Unreal RHI:

```cpp
#include "NictusCore/Runtime.h"

FNictusCoreRuntime Runtime;
FString Error;
if (!Runtime.Initialize(AdapterLuidLow, AdapterLuidHigh, Error))
{
    UE_LOG(LogTemp, Error, TEXT("%s"), *Error);
}
```

`FNictusCoreSession::OnEvent` is broadcast on the game thread by the core
ticker. Native event payloads are copied before dispatch.

## Shared D3D12 texture

The session creates a 4-slot BGRA8 shared ring and binds it to Core:

```cpp
Session.InitializeSharedVideo(D3D12Device, Width, Height, Error);
Session.SubmitTexture(
    NativeD3D12Resource,
    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
    EngineFence,
    EngineFenceValue,
    TimestampNs);
```

The source fence identifies completion of engine writes. Core signals the
shared release fence after conversion. Slots are returned to the ring from the
game-thread `TextureReleased` event.

The caller owns Unreal RHI integration and must submit from the render thread
with the native D3D12 resource state that the engine expects.

## Audio

`SubmitAudio` accepts exactly 480 frames of interleaved stereo float32 at
48 kHz, one 10 ms block. The application can reblock Unreal audio render
callbacks before submission.

## Input

`FNictusCoreEvent::Input` contains typed keyboard or mouse data. The Plugin
does not inject into Slate or Enhanced Input automatically. Projects should
map scan codes or virtual keys to their own input action layer.
