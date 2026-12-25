# Unreal Agent Bridge

> The Unreal Agent bridge maps local Named Pipe JSON-RPC calls to game-owned Nictus Core sessions while keeping all media inside the Unreal process.

## Read This When

Read this page before changing the Agent-to-Unreal control protocol, Unreal
session lifecycle, game startup integration, or the `app/agent` process that
launches Unreal games.

## Responsibilities

The Unreal `NictusAgentBridge` Module provides:

- a Named Pipe client that connects to the pipe created by the Agent before it
  launches the game;
- a one-time token and protocol-version handshake;
- length-prefixed JSON-RPC 2.0 requests and notifications;
- game-thread creation and destruction of `FNictusCoreRawSession` objects;
- forwarding of Core offers, ICE candidates, connection state, errors, and
  closure to the Agent;
- forwarding of answers, remote ICE candidates, and close requests from the
  Agent to Core.

It deliberately excludes gateway protobuf types, Agent discovery, Broker
capabilities, game process launching, screen capture, texture transfer over
IPC, and Agent-side implementation. The reference `app/agent` advertises games
through Gateway, uses this bridge only for games explicitly configured with
`integration = "unrealBridge"` in the Agent's TOML configuration, launches
the selected game for one session, creates its Named Pipe server, converts
Gateway signaling to these private DTOs, and supervises that process until the
session ends. Games configured as `"wgc"` use Agent-owned WGC window capture
instead.

## Source Map

| Component                | Entry point                                                                 | Responsibility                                                    |
| ------------------------ | --------------------------------------------------------------------------- | ----------------------------------------------------------------- |
| Public bridge API        | `plugins/unreal/Source/NictusAgentBridge/Public/NictusAgentBridge/Bridge.h` | Game-thread owner, session delegates, and environment config      |
| Bridge orchestration     | `plugins/unreal/Source/NictusAgentBridge/Private/Bridge.cpp`                | Pipe workers, handshake, RPC dispatch, and Core session lifecycle |
| Pipe transport           | `plugins/unreal/Source/NictusAgentBridge/Private/BridgeTransport.cpp`       | Overlapped Named Pipe I/O and 4-byte framing                      |
| JSON protocol            | `plugins/unreal/Source/NictusAgentBridge/Private/BridgeProtocol.cpp`        | RPC conversion between JSON DTOs and typed Core values            |
| Core runtime and session | `plugins/unreal/Source/NictusCore/Public/NictusCore/`                       | WebRTC session and D3D12 shared texture bridge                    |
| Plugin module list       | `plugins/unreal/NictusCore.uplugin`                                         | Loads `NictusCore` and `NictusAgentBridge`                        |
| Distribution staging     | `build.ts`                                                                  | Copies both Modules and native Core binaries                      |
| Agent configuration      | `app/agent/src/config.rs`                                                    | TOML runtime configuration and game integration modes             |
| Game catalog             | `app/agent/src/game/mod.rs`                                                  | Game definitions and integration modes advertised by the Agent    |
| Selected game launch     | `app/agent/src/game/instance.rs`                                             | Game process launch, bridge validation, and session ownership     |
| Game process supervisor  | `app/agent/src/game/process.rs`                                              | Random identity, owner-only pipe creation, launch, and Job Object |
| Game bridge client       | `app/agent/src/game/bridge.rs`                                               | Handshake, framing, RPC correlation, and notification routing     |
| Gateway session adapter  | `app/agent/src/game/session.rs`                                              | Maps Broker sessions and signals onto private bridge JSON         |

## Design

### Process and dependency boundaries

```text
Agent process
  one Gateway and Broker registration
  source catalog (configured games)
  one active source permit
  selected game
    Named Pipe server
    game process supervision

Unreal game process
  NictusAgentBridge (pipe client and JSON-RPC dispatcher)
    -> NictusCore
      -> nictus-core.dll
```

The dependency direction is always `NictusAgentBridge -> NictusCore`. Core does
not know that an Agent exists. The bridge must not serialize Gateway types;
the future Agent implementation translates between the Gateway domain and the
private Bridge protocol at its process boundary.

When a session selects a bridge-backed game, the Agent creates one unique local pipe
with remote clients rejected and an ACL limited to the current user. It
launches only that game with:

```text
NICTUS_BRIDGE_PIPE=<pipe name or full \\.\pipe\ path>
NICTUS_BRIDGE_TOKEN=<one-time random token>
```

The bridge never receives Broker credentials or TLS identities. Only one game
session can be active on an Agent. Closing the session destroys its pipe and
game process.

### Transport framing

Named Pipes are byte streams, so every message is framed as:

```text
4-byte unsigned little-endian payload length
UTF-8 JSON payload
```

Payloads must be non-empty and may not exceed 1 MiB. One connection carries
multiple concurrent sessions keyed by `sessionId`.

The Agent is the transport server. The Unreal bridge is the transport client
and must use the full-duplex overlapped pipe handle. JSON-RPC is bidirectional:
the plugin sends the initial `bridge.hello` request, and after the Agent
acknowledges it, the Agent sends calls to the plugin while the plugin sends
notifications back.

### Handshake

Immediately after connecting, the plugin sends:

```json
{
  "jsonrpc": "2.0",
  "id": "nictus-plugin-hello",
  "method": "bridge.hello",
  "params": {
    "token": "<NICTUS_BRIDGE_TOKEN>",
    "protocolVersion": 1,
    "pluginVersion": "0.3.0",
    "role": "unrealGame"
  }
}
```

The Agent must validate the token and protocol version before dispatching any
other request, then return:

```json
{
  "jsonrpc": "2.0",
  "id": "nictus-plugin-hello",
  "result": {
    "accepted": true
  }
}
```

The plugin does not process Agent calls until this handshake succeeds. A
rejected, malformed, or timed-out handshake closes the connection and raises
`OnDisconnected` on the game thread.

### Agent-to-plugin calls

Every call requires a JSON-RPC `id`. Standard error codes are used for parse,
invalid-request, unknown-method, and invalid-parameter failures. Game-side
application failures use `-32000`.

Each request wraps the parameter objects shown below in the standard envelope:

```json
{
  "jsonrpc": "2.0",
  "id": 41,
  "method": "session.open",
  "params": {}
}
```

`bridge.describe` returns static plugin and ABI capabilities:

```json
{
  "role": "unrealGame",
  "pluginVersion": "0.3.0",
  "protocolVersion": 1,
  "capabilities": {
    "sender": true,
    "audio": true,
    "sharedTexture": true,
    "sharedTextureApi": "d3d12",
    "videoCodecs": ["av1", "avc", "hevc"]
  }
}
```

These are the codec choices recognized by the plugin ABI. The selected encoder
still has to be available for the game's Unreal RHI adapter when that session
opens.

`session.open` creates one Core session from the complete configuration:

The `params` value must contain `sessionId`, `session`, and an optional
`audioEnabled` boolean. `sessionId` must equal `session.id`.

```json
{
  "sessionId": "session-123",
  "session": {
    "id": "session-123",
    "video": {
      "codec": "avc",
      "width": 1920,
      "height": 1080,
      "fps": 60,
      "bitrateKbps": 12000
    },
    "iceServers": [
      {
        "urls": ["stun:stun.example.com:3478"],
        "username": "optional-user",
        "credential": "optional-credential"
      }
    ]
  },
  "audioEnabled": true
}
```

The plugin initializes `FNictusCoreRawSession`, invokes the game-thread initializer
registered through `StartFromEnvironment`, and only starts local offer
generation when that callback returns true. A failed initializer returns
`session.open` as `-32000`; the game must release any partially created
resources before returning false. The successful result is:

```json
{
  "sessionId": "session-123"
}
```

`session.signal` accepts a remote offer, answer, or ICE candidate:

```json
{
  "sessionId": "session-123",
  "signal": {
    "kind": "answer",
    "descriptionType": "answer",
    "sdp": "v=0..."
  }
}
```

For an ICE candidate, `kind` is `iceCandidate` and the signal object contains
`candidate`, `sdpMid`, and `sdpMlineIndex` (`0` through `255`). Description
kinds are `offer`, `answer`, and `iceCandidate`; description types are `offer`,
`prAnswer`, `answer`, and `rollback`. A successful call returns
`{"sessionId":"...","accepted":true}`.

`session.close` destroys one plugin-owned session and returns its `sessionId`.
The operation is idempotent: closing an unknown or already closed session
returns success, so the Agent can use it as best-effort cleanup after a
`session.open` timeout or cancellation.

### Plugin-to-Agent notifications

Notifications have no `id`:

- `session.ready`: Core accepted session creation.
- `session.signal`: a local offer or local ICE candidate. Its parameter shape
  is identical to the `session.signal` call above.
- `session.state`: `state` is `new`, `connecting`, `connected`, `disconnected`,
  `failed`, or `closed`.
- `session.error`: numeric Core `status` and diagnostic `message`.
- `session.closed`: the Core session closed independently of an Agent
  `session.close` request.

For a successful `session.open`, the plugin enqueues the response before any
`session.ready` or `session.signal` notification for that session. The Agent
may therefore create its Broker-side mapping from the response before
forwarding the first Core offer.

## Implementation

1. The game creates `FNictusCoreRuntime` on the Unreal RHI adapter and calls
   `FNictusAgentBridge::StartFromEnvironment`.
2. Reader and writer worker threads connect to the Agent pipe and wait for the
   handshake to complete.
3. The reader thread parses complete JSON frames and places session commands in
   an MPSC queue. `FTSTicker` drains that queue on the game thread.
4. `session.open` creates an `FNictusCoreRawSession`, invokes the game-thread
   initializer, owns the session, and starts offer generation.
5. Core events arrive on the game thread through the existing session ticker.
   Bridge converts signals, state, errors, and closure to outbound
   notifications for the writer thread.
6. The response for `session.open` is queued during the same game-thread tick.
   Core notifications can only be dispatched by a later game-thread tick, so
   the response is always written before the first notification.
7. Pipe EOF or a write failure disconnects the bridge, discards queued
   commands, closes every owned Core session, and raises `OnDisconnected`.
8. `Stop` cancels pipe I/O, joins both workers, removes the ticker, closes all
   sessions, and releases bridge-owned queues and events.

The reference Unreal demo keeps this orchestration in a
`UGameInstanceSubsystem`. It remains inactive unless the two bridge environment
variables are present. When active, it:

- creates Core on the Unreal RHI adapter LUID;
- hooks Slate's `OnBackBufferReadyToPresent` render-thread callback;
- copies the D3D12 back buffer into four fenced BGRA8 RHI capture textures and
  reuses a texture only after the plugin's ring-copy completion fence;
- submits the capture texture to the plugin's shared D3D12 ring, letting Core
  scale that viewport-sized source to the session's requested output
  resolution;
- taps the Unreal main submix and reblocks stereo 48 kHz audio into 10 ms Core
  blocks;
- maps remote keyboard, mouse, and cursor events through `GameViewportClient`.

## Collaborators

| Consumer                   | Contract                                                                          |
| -------------------------- | --------------------------------------------------------------------------------- |
| Unreal game Module         | Creates Core runtime, starts bridge, binds render/audio/input hooks on open       |
| `FNictusCoreRawSession`    | Owns WebRTC, media, signaling, remote input, and game-thread events               |
| Agent process              | Creates pipe server, launches game, supplies environment, supervises the game    |
| Gateway session adapter    | Converts Gateway session signaling into private bridge JSON at the Agent boundary |

## Invariants and Failure Handling

- Only one Agent pipe connection is active for one bridge instance, and only
  one game bridge may be active per Agent.
- The Agent must create the server before launching the game and must reply to
  `bridge.hello` before sending session calls.
- Messages are capped at 1 MiB; oversized or empty frames disconnect.
- Session IDs are unique among live sessions. `session.open` rejects duplicates.
- Session creation, signal application, closure, and delegate broadcasts occur
  on the game thread.
- Pipe read and write workers never block the game thread or render thread.
- Every live session has one `FNictusCoreRawSession`; pipe loss closes all of them.
- `FNictusCoreRuntime` must remain alive until `FNictusAgentBridge::Stop`
  returns.
- Video frames, audio samples, D3D12 handles, shared fences, and input events
  never pass through the pipe.
- A process crash or exit of either side produces pipe EOF. The Agent places
  the active game in a Windows Job Object with `KILL_ON_JOB_CLOSE`; ending the
  session or Agent terminates that game.

## Change Checklist

```powershell
node build.ts build --debug --skip-console
git diff --check
```

The repository build stages both Unreal Modules but does not compile Unreal
Editor projects. A complete C++ compile and pipe/runtime test require an
Unreal project and a packaged game launched by the Agent.

## Related Documents

- [Unreal plugin](unreal.md)
- [Native sender overview](overview.md)
- [Source-agnostic media session](sdk/media-session.md)
- [Agent reference application](../../integration/apps/agent.md)
