# Nictus Agent Bridge Unreal Plugin

> The standalone `NictusAgentBridge` Unreal Plugin adapts the Rust
> `agent-bridge` library to game-owned `NictusCore` sessions. The library, not
> the Unreal module, owns the pipe, framing, handshake, and worker lifecycle.

## Read This When

Read this page before changing the Agent-to-game Named Pipe protocol, the
process launch handshake, `crates/agent-bridge` public APIs or C ABI, or the
optional Unreal bridge Plugin.

## Responsibilities

`NictusAgentBridge` adds one optional Unreal Plugin that:

- declares an explicit dependency on the standalone `NictusCore` Plugin;
- links the C ABI exported by `crates/agent-bridge`;
- drains polling events on a game-thread ticker;
- converts bridge `MediaSessionConfig` and `Signal` JSON into
  `FNictusCoreRawSessionConfig` and `FNictusCoreSignal`;
- forwards Core signals, state, errors, and closure back to the bridge library;
- runs the application-owned session initializer before accepting `Start`.

The Rust `nictus-agent-bridge` library owns:

- the process-wide `\\.\pipe\nictus-agent-bridge` Named Pipe server/client;
- four-byte big-endian length framing and JSON serialization;
- the startup `Start`/`StartResult` handshake;
- full-duplex read/write jobs and a game-side polling queue;
- Agent-side PID correlation and one-session-per-connection enforcement.

The bridge deliberately excludes Gateway and Broker types, game process
launching, desktop capture, texture or audio transfer, and input injection.

## Source Map

| Component                 | Entry point                                                                                   | Responsibility                                                            |
| ------------------------- | --------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------- |
| Bridge protocol types     | `crates/agent-bridge/src/protocol.rs`                                                         | Core-independent session configuration, signaling, and state DTOs         |
| Pipe transport and server | `crates/agent-bridge/src/lib.rs`                                                              | Named Pipe server/client, framing, handshake, and channels                |
| Game-side C ABI           | `crates/agent-bridge/src/ffi.rs` and `crates/agent-bridge/include/nictus_agent_bridge.h`      | Polling bridge client, outbound messages, and lifecycle                   |
| Agent child launcher      | `app/agent/src/service/session/child.rs`                                                      | Launches the game, correlates PID, performs startup, relays media control |
| Agent/Core conversion     | `app/agent/src/service/compatible.rs`                                                         | Converts Core session and signaling values at the bridge boundary         |
| Unreal public API         | `plugins/unreal/NictusAgentBridge/Source/NictusAgentBridge/Public/NictusAgentBridge/Bridge.h` | Game-thread owner and delegates                                           |
| Unreal event adapter      | `plugins/unreal/NictusAgentBridge/Source/NictusAgentBridge/Private/Bridge.cpp`                | Polling dispatch and Core session lifecycle                               |
| Unreal JSON adapter       | `plugins/unreal/NictusAgentBridge/Source/NictusAgentBridge/Private/BridgeProtocol.cpp`        | Bridge JSON mapping only; no pipe or framing code                         |
| UBT module                | `plugins/unreal/NictusAgentBridge/Source/NictusAgentBridge/NictusAgentBridge.Build.cs`        | Links and stages the bridge library                                       |
| Plugin descriptor         | `plugins/unreal/NictusAgentBridge/NictusAgentBridge.uplugin`                                  | Enables one bridge module and depends on `NictusCore`                     |
| Distribution staging      | `build.ts`                                                                                    | Generates the bridge import library and stages its DLL                    |

## Design

### Process and plugin boundaries

```text
Agent process
  NictusAgentBridge crate: BridgeServer + PID correlation
    -> fixed Windows Named Pipe
      -> game process
        NictusAgentBridge Plugin
          -> nictus_agent_bridge.dll
          -> NictusCore Plugin
            -> nictus-core.dll
```

```text
NictusAgentBridge.uplugin
  -> NictusCore.uplugin
```

`NictusCore` does not reference `NictusAgentBridge` or `nictus-agent-bridge`.
The bridge crate owns Core-independent protocol declarations whose Serde
representations match the values used by the Agent and Unreal. `app/agent`
converts Core session and signaling values to and from those declarations at
the application boundary; neither Core nor the bridge crate depends on the
other. The generated bridge DLL must not import Core, FFmpeg, WebRTC, D3D, or
other native media libraries.

The Agent owns one exclusive server for the fixed pipe name. It launches a
configured game with `kill_on_drop`, accepts connections on a replacement pipe
instance, and correlates the client PID reported by Windows with the process it
launched. No token or per-process pipe name is passed through the environment.

### Transport and startup

Named Pipes are byte streams. Every message is:

```text
4-byte unsigned big-endian payload length
UTF-8 JSON payload
```

Before the channel starts, the Agent sends a private `Start` message containing
one `MediaSessionConfig`. The child bridge library performs no Core work. It
publishes a polling `Start` event with that configuration and waits for the
host to call `nictus_agent_bridge_client_start_result`.

If the game rejects the session, the library sends the `StartResult` error and
closes. If accepted, it sends success and starts relaying `Message::Signal`,
`Message::StateChange`, and `Message::Error` over the same full-duplex socket.

`MediaSessionConfig` fields use camel case:

```json
{
    "id": "session-123",
    "video": {
        "codec": "avc",
        "resolution": {
            "width": 1920,
            "height": 1080
        },
        "fps": 60,
        "minBitrateKbps": 2000,
        "bitrateKbps": 8000,
        "maxBitrateKbps": 12000
    },
    "activeOffer": false,
    "audioEnabled": true,
    "iceServers": [],
    "pacerBurstIntervalMs": null,
    "fieldTrials": null,
    "encoderImplementation": {
        "Nvidia": "avc"
    }
}
```

The bridge's complete `MediaSessionConfig` DTO is serialized. The Unreal
adapter currently consumes the session identity, video settings, offer role,
audio flag, and ICE servers; the game still selects its process-local encoder
for its RHI adapter.

Signals use the bridge `Signal` externally tagged Serde representation, which
matches Core's JSON schema:

```json
{
    "Offer": {
        "type": "offer",
        "sdp": "v=0..."
    }
}
```

```json
{
    "IceCandidate": {
        "candidate": "candidate:...",
        "sdp_mid": "0",
        "sdp_mline_index": 0
    }
}
```

The current Agent is the WebRTC offerer. It sends `activeOffer = false` in the
session configuration, forwards the Console offer through `Signal`, and Core
answers it. A game that owns the offerer role can still request
`activeOffer = true`.

### Game-side C ABI

The library exports ABI version 1 through
`nictus_agent_bridge_get_abi_version`. The Unreal module rejects a mismatch
before creating a bridge client.

The host creates one `NictusAgentBridgeClient` and polls it without blocking in
its game ticker. Event payloads are owned until released with
`nictus_agent_bridge_event_free`:

| Event    | Payload                                               |
| -------- | ----------------------------------------------------- |
| `Start`  | `MediaSessionConfig` JSON                             |
| `Signal` | `Signal` JSON                                         |
| `State`  | lowercase `new` through `closed` state name           |
| `Error`  | diagnostic text                                       |
| `Closed` | optional diagnostic text from pipe EOF or I/O failure |

Outbound functions queue one signal, state change, or diagnostic message. The
library serializes and writes asynchronously; they never block the game thread.

## Implementation

1. The game creates `FNictusCoreRuntime` on its Unreal RHI adapter.
2. `FNictusAgentBridge::Start` checks both ABI versions, creates the Rust
   client, and registers a core ticker.
3. The Rust worker opens the fixed pipe. The Agent sends `Start`.
4. `client_poll` returns a `Start` event. The Unreal ticker parses the JSON and
   creates `FNictusCoreRawSession` with `bActiveOffer` and all three bitrate
   values from the request.
5. The Plugin invokes the application initializer on the game thread with the
   parsed Core session configuration. The game prepares resources using the
   same dimensions, frame rate, bitrate limits, and audio flag as Core. On
   success it registers the Core event forwarder and sends an accepted
   `StartResult`; on failure it closes Core and sends the diagnostic.
6. The Rust library converts the connection into a `Channel`. Inbound Agent
   signals are returned as polling events, and Core signals/state/errors are
   queued back through the C ABI.
7. Pipe EOF or an I/O failure emits `Closed`. The Plugin closes the game-owned
   Core session, clears bridge state, and broadcasts `OnDisconnected` on the
   game thread.
8. `Stop` destroys the Rust client, joins its worker, removes the ticker, and
   closes any owned Core session.

The transport retains the first read, write, or framing failure reported by
either background task, so the Agent logs the concrete pipe error instead of a
generic closed-socket message. Bridge worker failures are also written to the
game process's stderr, which the Agent forwards alongside the game's own logs.

The build stages `dist/plugins/unreal/NictusAgentBridge`, containing source,
the C header, `nictus-agent-bridge.lib`, and `nictus_agent_bridge.dll`.

## Collaborators

| Consumer                    | Contract                                                                       |
| --------------------------- | ------------------------------------------------------------------------------ |
| Agent process               | Owns the pipe server, launches the game, and relays Console signaling          |
| `nictus-agent-bridge` crate | Owns Core-independent protocol DTOs, transport, handshake, and game-side C ABI |
| `NictusAgentBridge` Plugin  | Pumps FFI events and maps Core JSON without reimplementing transport           |
| `NictusCore` Plugin         | Owns the game-process WebRTC session, media, and shared textures               |

## Invariants and Failure Handling

- One Agent pipe connection owns one bridge session at a time.
- The Agent creates the pipe server before launching the game and correlates
  the accepted client by PID.
- Framing is big-endian; the bridge crate is the only implementation of it.
- The bridge crate has no dependency on `nictus-core`, Gateway, or Broker.
- Only `app/agent` converts between bridge protocol DTOs and Core session types.
- The bridge DLL imports no Core, FFmpeg, WebRTC, or graphics runtime library.
- `NictusCore` has no dependency on the bridge crate or Plugin.
- Start, signal, failure, and closure translation run on the game thread.
- Rust pipe I/O and its Tokio runtime stay off the game and render threads.
- Every live session owns one `FNictusCoreRawSession`; pipe loss closes it.
- `FNictusCoreRuntime` must outlive `FNictusAgentBridge::Stop`.
- Video, audio, D3D12 handles, fences, and input events never cross the pipe.
- A game process exit or Agent drop closes the pipe and terminates the child
  through the Agent's process ownership.

## Change Checklist

```powershell
cargo check -p nictus-agent-bridge -p nictus-agent
cargo clippy -p nictus-agent-bridge -p nictus-agent --all-targets --no-deps -- -D warnings
npm run check:build
node build.ts build --debug --skip-console
git diff --check
```

The repository build stages both Plugins but does not invoke UnrealBuildTool.
A full end-to-end test also requires an Unreal project and a packaged game
launched by a real Agent; compilation alone does not validate pipe timing or
WebRTC exchange.

## Related Documents

- [Nictus Core Unreal Plugin](CoreSenderUnreal.md)
- [Native sender overview](CoreSenderOverview.md)
- [Source-agnostic media session](CoreSenderSdkMediaSession.md)
- [Agent reference application](IntegrationAppsAgent.md)
