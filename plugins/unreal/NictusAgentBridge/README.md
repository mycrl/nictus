# Nictus Agent Bridge for Unreal Engine

`NictusAgentBridge` is an optional Unreal Plugin that depends on `NictusCore`.
It connects a game launched by the Nictus Agent to Core sessions owned by that
game process.

The bridge implementation is not in this Plugin. The Rust
`nictus-agent-bridge` crate owns:

- the Agent-wide `\\.\pipe\nictus-agent-bridge` Named Pipe transport;
- the four-byte big-endian JSON framing and full-duplex worker;
- process startup configuration and the explicit start result;
- WebRTC signaling, state, and error messages;
- the child-side polling queue exported through `nictus_agent_bridge.h`.

The library exchanges its Core-independent `MediaSessionConfig` and `Signal`
DTOs through their Serde JSON representation. The Agent converts those values
against Core, while the Unreal module maps the JSON payloads into
`FNictusCoreRawSessionConfig` and `FNictusCoreSignal` and dispatches Core events
on the game thread.

## Install

Copy both `dist/plugins/unreal/NictusCore` and
`dist/plugins/unreal/NictusAgentBridge` into a project's `Plugins` directory.
The bridge Plugin declares a dependency on `NictusCore`.

## Usage

Create `FNictusCoreRuntime` first, then start the bridge:

```cpp
#include "NictusAgentBridge/Bridge.h"

FNictusAgentBridge Bridge;

Bridge.OnDisconnected.AddLambda([](const FString &Reason)
{
    UE_LOG(LogTemp, Warning, TEXT("Nictus Agent disconnected: %s"), *Reason);
});

auto InitializeSession = [](
                             const FString &SessionId,
                             const FNictusCoreRawSessionConfig &Config,
                             FNictusCoreRawSession &Session,
                             FString &Error)
{
    Session.OnEvent.AddLambda([](const FNictusCoreEvent &Event)
    {
        // Map input, cursor, audio, and render hooks owned by the game.
    });

    return true;
};

FString Error;
if (!Bridge.Start(Runtime, MoveTemp(InitializeSession), Error))
{
    UE_LOG(LogTemp, Error, TEXT("%s"), *Error);
}
```

The Agent launches the game, correlates the pipe connection by process ID, and
sends one `MediaSessionConfig`. The Unreal game-thread ticker drains Start,
Signal, State, Error, and Closed events from the bridge library. A successful
initializer creates one Core session and completes the startup handshake. The
initializer receives the parsed Core configuration, including the requested
resolution, frame rate, codec, bitrate limits, and audio flag, so game-owned
video and audio resources use the same values as Core.

The Agent is the WebRTC offerer in the current integration. The configuration
therefore carries `activeOffer = false`; Core receives the remote offer through
`ReceiveSignal` and emits its answer. Media, audio, textures, and input remain
inside the game process and never cross the pipe.
