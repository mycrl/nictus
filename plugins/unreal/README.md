# Nictus Core for Unreal Engine

`NictusCore` is a Windows x64 Unreal Engine 5 sender Plugin. It wraps the
source-agnostic Nictus media session and includes an optional local bridge that
lets an Agent process control game-owned sessions over a Named Pipe. The
Plugin does not implement Gateway, Broker, Agent registration, desktop capture,
or input injection.

The Plugin supplies these pieces:

- `FNictusCoreRuntime`, which owns the shared D3D11 device used by Nictus;
- `FNictusCoreRawSession`, which accepts engine render targets, audio, and core
  signaling messages;
- `D3D12SharedRing`, which copies Unreal D3D12 render targets into persistent
  shared textures and synchronizes them with Core through a shared fence;
- `FNictusAgentBridge`, which connects to an Agent-owned Named Pipe, receives
  session configuration and remote signaling, and returns Core signaling and
  state.

Nictus remains D3D11 internally. Core opens the ring's D3D12 shared resources
through its D3D11 device, converts BGRA8 to NV12 with D3D11 Video Processor, and
passes the NV12 texture to the current hardware encoder.

## Build and install

Run the repository build on Windows:

```powershell
node build.ts build --debug
```

The staged Plugin is written to:

```text
dist/plugins/unreal/NictusCore/
```

Copy `NictusCore` to a project's `Plugins` directory, or to an Unreal Engine
installation's `Engine/Plugins` directory.

The package contains two Modules:

```text
Source/
  NictusCore/          Pure Core Runtime and Session wrapper
  NictusAgentBridge/   Named Pipe control channel and Core session dispatcher
```

`NictusAgentBridge` depends on `NictusCore`. `NictusCore` does not depend on
the Agent bridge.

The generated `ThirdParty` directory contains:

```text
ThirdParty/Nictus/
  Include/nictus.h
  Include/nictus/d3d12-shared-ring.h
  Lib/Win64/nictus-core.lib
  Bin/Win64/nictus-core.dll
  Bin/Win64/avcodec-62.dll
  Bin/Win64/avutil-60.dll
  Bin/Win64/swresample-6.dll
  Bin/Win64/swscale-9.dll
```

## Runtime lifecycle

Obtain the LUID from the Unreal RHI adapter used for the game viewport, then
create one runtime on that adapter:

```cpp
#include "NictusCore/Runtime.h"

FNictusCoreRuntime Runtime;
FString Error;
if (!Runtime.Initialize(AdapterLuidLow, AdapterLuidHigh, Error))
{
    UE_LOG(LogTemp, Error, TEXT("%s"), *Error);
}
```

The LUID is required because D3D11 and D3D12 resources can only be shared on
the same physical adapter. `Initialize()` without a LUID lets Nictus select an
adapter automatically, which is useful only when the engine render device is
not being shared with Core.

## Raw media session

Create one session from the typed Unreal configuration:

```cpp
FNictusCoreRawSessionConfig Config;
Config.Session.Id = TEXT("game-session");
Config.Session.Video.Codec = ENictusCoreVideoCodec::AVC;
Config.Session.Video.Width = 1920;
Config.Session.Video.Height = 1080;
Config.Session.Video.Fps = 60;
Config.Session.Video.BitrateKbps = 12000;
Config.bAudioEnabled = true;

FNictusCoreIceServer IceServer;
IceServer.Urls.Add(TEXT("stun:stun.example.com:3478"));
Config.Session.IceServers.Add(IceServer);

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

Session.Start();
```

## Agent bridge

The Agent owns the game lifecycle and the Named Pipe server. Before launching
the game it creates a local pipe, passes the pipe name and one-time token in
the environment, and then accepts a single game connection:

```powershell
NICTUS_BRIDGE_PIPE=nictus-agent-<random>
NICTUS_BRIDGE_TOKEN=<one-time-token>
```

The reference Agent can create the pipe, set these variables, launch a packaged
game, and keep the game in a Job Object:

```powershell
agent.exe --config .\agent.toml
```

The corresponding TOML configuration contains:

```toml
name = "Unreal Game"

[broker]
url = "http://127.0.0.1:8080"

[capture.monitor]
resolutions = [
    { width = 1920, height = 1080 },
    { width = 1280, height = 720 },
]
frame-rates = [30, 60]
audio = true

[[capture.games]]
id = "my-game"
name = "My Game"
executable = 'C:\Games\MyGame\Binaries\Win64\MyGame.exe'
arguments = ["-fullscreen"]
integration = "unrealBridge"
```

The game entry's ordered `arguments` are passed to the executable. The Agent
supplies the bridge pipe and token only through the child process environment.

Start the bridge after the game has created its Core runtime on the Unreal RHI
adapter:

```cpp
#include "NictusAgentBridge/Bridge.h"

FNictusAgentBridge Bridge;

Bridge.OnSessionClosed.AddLambda(
    [](const FString &SessionId, FNictusCoreRawSession *Session)
    {
        // Release engine-side hooks that refer to Session.
    });

Bridge.OnDisconnected.AddLambda(
    [](const FString &Reason)
    {
        UE_LOG(LogTemp, Warning, TEXT("Nictus Agent disconnected: %s"), *Reason);
    });

auto InitializeSession = [D3D12Device](
                             const FString &SessionId,
                             FNictusCoreRawSession &Session,
                             FString &Error)
{
    if (!Session.InitializeSharedVideo(D3D12Device, 1920, 1080, Error))
    {
        return false;
    }

    Session.OnEvent.AddLambda([](const FNictusCoreEvent &Event)
    {
        // Map remote input to the game's own input layer.
    });

    return true;
};

FString BridgeError;
if (!Bridge.StartFromEnvironment(Runtime, MoveTemp(InitializeSession), BridgeError))
{
    UE_LOG(LogTemp, Error, TEXT("%s"), *BridgeError);
}
```

The initializer runs on the game thread after Core creates the session and
before the plugin starts negotiation. Returning false rejects `session.open`
and prevents any Core offer from being generated. The game can bind its D3D12
device, audio sampler, cursor state, and input mapping there. If initialization
fails, the callback must release any partially acquired game resources before
returning.

The Agent sends `session.open` with the complete Core session configuration.
After the plugin acknowledges that call, `session.signal` and `session.state`
notifications carry offers, ICE candidates, connection state, errors, and
closure. The Agent sends answers, remote ICE candidates, and `session.close`
back through the same pipe.

The pipe carries control data only. Video, audio, and shared textures remain
inside the Unreal process and are sent directly by Core over WebRTC.

The complete framing, handshake, method, and payload contract is documented
under `docs/core/sender/unreal-agent-bridge.md` in the Nictus repository.

Signal events use `FNictusCoreEvent::Signal`, a typed mirror of the core
`Signal` value. Offers and answers carry `Sdp`; ICE candidates carry
`Candidate`, `SdpMid`, and `SdpMlineIndex`. Map those fields to the
application's signaling transport, then pass a remote signal back:

```cpp
FNictusCoreSignal Signal;
Signal.Kind = ENictusCoreSignalKind::Answer;
Signal.DescriptionType = ENictusCoreDescriptionType::Answer;
Signal.Sdp = RemoteSdp;
Session.ReceiveSignal(Signal);
```

ICE candidates use the same method with
`ENictusCoreSignalKind::IceCandidate`. The Plugin deliberately does not define
a Gateway dependency or a second signaling schema.

## Shared video

Create the shared ring with Unreal's native `ID3D12Device`:

```cpp
Session.InitializeSharedVideo(D3D12Device, Width, Height, Error);
```

For each frame, copy the viewport target into a source resource and pass the
source fence that proves the engine's copy has completed:

```cpp
uint64 CompletionFenceValue = 0;
const auto Status = Session.SubmitTexture(
    NativeD3D12Resource,
    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
    EngineFence,
    EngineFenceValue,
    TimestampNs,
    &CompletionFenceValue);
```

The source resource state is restored by the ring. `SubmitTexture` returns
`NictusCoreStatusWouldBlock` when all ring slots are occupied. Core emits
`NictusCoreEventTextureReleased` after it finishes reading the shared texture;
the Plugin returns that slot to the ring before broadcasting the event.

`CompletionFenceValue` is signaled by the ring's D3D12 copy queue after it has
finished reading the source resource. Before reusing that source resource,
check `Session.IsTextureFenceComplete(CompletionFenceValue)`. Use a small
source-resource pool when frames may overlap.

Core's encoder consumes its own NV12 texture produced from the shared BGRA8
slot and scales it to the session's configured output resolution. The engine
therefore does not wait for the encoder to finish before reusing a source
resource, but it must still honor the ring completion fence and the ring's
internal shared fence wait before overwriting an already reused slot.

The caller owns Unreal RHI integration. This Plugin does not hook a viewport,
submit RHI commands, or infer the source resource state automatically.

## Audio

`SubmitAudio` accepts exactly 960 interleaved stereo float32 values: 480 frames
at 48 kHz, or one 10 ms block.

```cpp
Session.SubmitAudio(TArrayView<const float>(Block, 960), TimestampMs);
```

The application must reblock Unreal's audio render callback to this fixed size
before calling the session from a thread that does not block audio hardware.

## Remote input

When the browser sends keyboard or mouse input, `FNictusCoreEvent::Input`
contains a typed `NictusCoreInputEvent`. The Plugin does not inject into Slate,
Enhanced Input, or Unreal's viewport automatically. The game module should map
virtual-key or scan-code events to its own input layer.

Mouse movement can be relative or absolute according to the current browser
pointer mode. Button, wheel, keyboard state, scan-code extension, and receive
timestamp are all preserved in the event.

## Host cursor visibility

The engine owns its cursor rendering, so it must report changes to Core:

```cpp
Session.PublishHostCursorVisibility(bGameCursorVisible);
```

Core forwards that state over the input data channel. The browser shows and
uses an absolute cursor while the engine cursor is visible, and hides and locks
the pointer while the engine cursor is hidden. Core reports each change
immediately and resynchronizes the latest value once per second so a channel
that connects later still receives the current state.

## Threading

- Create and destroy the runtime and session on a lifecycle-owning thread.
- `SubmitTexture` may be called from the render thread.
- `OnEvent` is dispatched on the game thread by the core ticker.
- Native event payloads are copied before queueing, so borrowed callback memory
  is never retained.
- `Close` and the destructor wait for the native session worker and callbacks to
  stop.

## Current scope

- Sender only; no receiver or rendering path.
- Source-agnostic session only; no WGC or WASAPI capture.
- Unreal D3D12 render targets only; D3D11 Unreal projects are not supported by
  this shared ring.
- No Gateway dependency and no embedded Agent. The optional Agent bridge is a
  local control client only.
- Win64 only.
