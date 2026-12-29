# Nictus Core for Unreal Engine

`NictusCore` is a Windows x64 Unreal Engine 5 sender Plugin. It wraps the
current source-agnostic Nictus Core ABI and does not contain Agent bridge code.

The Plugin supplies:

- `FNictusCoreRuntime`, which creates the process-level sender runtime on the
  Unreal RHI adapter;
- `FNictusCoreRawSession`, which owns one asynchronous WebRTC session and
  dispatches copied Core events on the game thread;
- `FNictusCoreViewportVideo`, an optional binding that copies Unreal's finalized
  Slate back buffer into shared textures on Unreal's D3D12 command queue;
- `D3D12SharedRing`, which copies Unreal D3D12 render targets into persistent
  shared textures and synchronizes them with Core through one shared fence;
- typed entry points for signaling, three-value bitrate configuration, shared
  video, 10 ms audio blocks, host cursor visibility, and remote input events.

## Install

Run the repository build and copy `dist/plugins/unreal/NictusCore` into the
project's `Plugins` directory. The staged package contains `nictus-core.lib`,
`nictus-core.dll`, FFmpeg runtime DLLs, and the ABI v5 C header.

## Runtime

Create one runtime on the Unreal RHI adapter LUID:

```cpp
#include "NictusCore/Runtime.h"

FNictusCoreRuntime Runtime;
FString Error;
if (!Runtime.Initialize(AdapterLuidLow, AdapterLuidHigh, Error))
{
    UE_LOG(LogTemp, Error, TEXT("%s"), *Error);
}
```

Create and configure a session with all three bitrate values:

```cpp
FNictusCoreRawSessionConfig Config;
Config.Session.Id = TEXT("game-session");
Config.Session.Video.Codec = ENictusCoreVideoCodec::AVC;
Config.Session.Video.Width = 1920;
Config.Session.Video.Height = 1080;
Config.Session.Video.Fps = 60;
Config.Session.Video.MinBitrateKbps = 2000;
Config.Session.Video.BitrateKbps = 8000;
Config.Session.Video.MaxBitrateKbps = 12000;
Config.bAudioEnabled = true;
Config.bActiveOffer = false;

FNictusCoreRawSession Session;
if (!Session.Initialize(Runtime, Config, Error))
{
    UE_LOG(LogTemp, Error, TEXT("%s"), *Error);
}

Session.OnEvent.AddLambda([](const FNictusCoreEvent &Event)
{
    // Signals, state changes, errors, input, and texture releases arrive here
    // on the game thread.
});
```

`bActiveOffer = true` makes Core emit the initial local offer. With
`bActiveOffer = false`, Core waits for and answers the remote offer supplied
through `ReceiveSignal`. `FNictusCoreRawSession::Initialize` starts negotiation;
there is no separate `Start` call in ABI v5.

The application owns engine hooks. It must call `InitializeSharedVideo`, submit
render targets and audio blocks, map remote input to its input layer, and report
host cursor visibility. The Plugin never captures a viewport or injects input
into Slate.

## Scope

- Sender only and Win64 only.
- Unreal D3D12 shared textures; D3D11 projects are out of scope.
- Gateway, Broker, Agent, desktop capture, and USB/IP injection are excluded.
