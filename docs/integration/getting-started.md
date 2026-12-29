# Integrating Nictus

> This guide shows how to embed Nictus Core in an application or Unreal
> project, and where the application boundary sits for signaling, rendering,
> audio, and input.

## Read This When

Read this page before adding Nictus to a native application or Unreal Engine
project, choosing between direct Core integration and the Agent bridge, or
wiring a browser receiver to a sender. Use the linked implementation pages
when you need the full type and lifecycle contract.

## Responsibilities

This page is the entry point for integrators. It explains:

- which integration path matches the application;
- the minimum ownership and ordering rules for a working session;
- where signaling, media frames, audio, and input enter Core;
- how to install and enable the Unreal Plugins.

Detailed signaling, rendering, capture, codec, and input contracts remain in
the owning implementation pages linked from each section.

## Source Map

| Component                  | Entry point                         | Purpose                                                |
| -------------------------- | ----------------------------------- | ------------------------------------------------------ |
| Rust sender SDK            | `core/sender/src/lib.rs`            | `initialize`, `Nictus`, and session creation           |
| Native sender ABI          | `core/sender/include/nictus.h`      | C/C++ ABI v5 for native engine wrappers                |
| Browser receiver SDK       | `core/receiver/src/index.ts`        | `Nictus`, `MediaSessionConfig`, and session facade     |
| Unreal Core Plugin         | `plugins/unreal/NictusCore/`        | Runtime, raw session, signaling, and shared video      |
| Unreal Agent Bridge Plugin | `plugins/unreal/NictusAgentBridge/` | Agent-launched game process and Named Pipe adapter     |
| Distribution build         | `build.ts`                          | Stages installable Plugins under `dist/plugins/unreal` |

## Design

### Choose the integration boundary

Use the smallest path that matches who owns signaling and the render source:

| Application shape                                     | Use                                                                         | Signaling owner                  |
| ----------------------------------------------------- | --------------------------------------------------------------------------- | -------------------------------- |
| Windows application that captures a monitor or window | Rust `nictus-core` with `Nictus::create_capture_media_session`              | Application                      |
| Windows game or renderer that already produces frames | Rust `nictus-core` with `Nictus::create_media_session` and `MediaPublisher` | Application                      |
| Browser client                                        | TypeScript `@nictus/core` `Nictus` and `MediaSession`                       | Application provider             |
| Unreal game with its own signaling backend            | `NictusCore` Plugin only                                                    | Unreal game code                 |
| Unreal game launched and controlled by Nictus Agent   | `NictusCore` plus `NictusAgentBridge`                                       | Nictus Agent and the application |

Core owns WebRTC, codec selection, D3D11 conversion, media tracks, and input
transport. The application owns discovery, authentication, SDP/ICE delivery,
DOM elements, UI, and signaling transport. Gateway and Broker are reference
applications, not dependencies of Core or the Unreal Plugins.

### One session, one signaling contract

Both peers exchange only SDP descriptions and ICE candidates:

- The sender implements `MediaSessionSignaling`.
- The receiver supplies a `MediaSessionProvider`.
- The peer that creates the first offer must be selected consistently.

For the current browser-to-Agent flow, the browser creates the offer and the
sender uses `active_offer = false` (Unreal:
`FNictusCoreRawSessionConfig::bActiveOffer = false`). A sender that owns the
offer role sets it to `true`.

## Implementation

### 1. Native Rust sender: capture a monitor or window

Add `nictus-core` as a dependency of the Windows application, initialize the
process-wide runtime, and create one shared `Nictus` instance:

```rust
use nictus_core::Nictus;

if !nictus_core::initialize() {
    return Err("failed to initialize Nictus Core".into());
}

let nictus = Nictus::new()?;
```

`Nictus::new_for_adapter(luid)` is required when the application shares
textures with an existing D3D11 device. Use `Nictus::new()` when all capture
and encoding resources are created by Core.

Implement `MediaSessionSignaling` as an adapter around the application's
signaling transport. `on_signal` forwards local descriptions and ICE candidates;
`recv_signal` yields remote signals:

```rust
use std::sync::Arc;

use nictus_core::session::{MediaSessionSignaling, Signal};
use tokio::sync::{mpsc, Mutex};

#[derive(Clone)]
struct Signaling {
    outbound: mpsc::UnboundedSender<Signal>,
    inbound: Arc<Mutex<mpsc::UnboundedReceiver<Signal>>>,
}

#[async_trait::async_trait]
impl MediaSessionSignaling for Signaling {
    fn on_signal(&self, signal: Signal) {
        let _ = self.outbound.send(signal);
    }

    async fn recv_signal(&self) -> Option<Signal> {
        self.inbound.lock().await.recv().await
    }
}
```

Feed remote signals into the paired inbound sender. Core pulls them through
`recv_signal`, while values passed to `on_signal` are delivered to the remote
peer. The callback must not block. See
[MediaSession signaling](../core/sender/sdk/media-session.md) for the complete
callback contract.

Create a monitor or window capture session with all three bitrate values:

```rust
use nictus_core::{
    capture::audio::AudioCaptureOptions,
    capture::video::{CaptureInfo, list_monitors},
    codec::VideoCodecId,
    session::capture::CaptureMediaSessionConfig,
    session::{MediaSessionConfig, VideoResolution, VideoStreamConfig},
};

let monitor = list_monitors()?
    .into_iter()
    .find(|monitor| monitor.primary)
    .ok_or("no primary monitor")?;

let mut config = MediaSessionConfig::new(
    "application-session",
    VideoStreamConfig {
        codec: VideoCodecId::AVC,
        resolution: VideoResolution {
            width: 1920,
            height: 1080,
        },
        fps: 60,
        min_bitrate_kbps: 1_000,
        bitrate_kbps: 8_000,
        max_bitrate_kbps: 12_000,
    },
);
config.active_offer = false;

let mut capture = CaptureMediaSessionConfig::new(CaptureInfo::Monitor(monitor));
capture.audio = Some(AudioCaptureOptions::default());
capture.input_enabled = true;

let session = nictus
    .create_capture_media_session(config, capture, signaling)
    .await?;
```

With `input_enabled = true`, capture sessions install Core's USB/IP input
worker. If input must be delivered directly into an engine instead, use the
source-agnostic path below and register `MediaSession::set_input_handler`
before negotiation.

### 2. Native Rust sender: provide your own frames

Use `create_media_session` when the application already owns rendering,
audio, or an engine texture pipeline:

```rust
let session = nictus.create_media_session(config, signaling).await?;

session.set_input_handler(|event| {
    // Copy or enqueue the event for the application's input layer.
    let _ = event;
});

session.publisher().publish_video(&video_frame);
session.publisher().publish_audio(&audio_frame);
session
    .host_cursor_publisher()
    .publish_cursor_state(nictus_core::input::HostCursorState::new(false));
```

`MediaPublisher` is cloneable and may be moved to a capture or render thread.
Frames published before WebRTC reaches the connected state are discarded.
Construct D3D11-backed `VideoFrame` values from the same `Graphics` device as
the session. Rust `AudioFrame` values use interleaved signed 16-bit PCM. See
[MediaSession](../core/sender/sdk/media-session.md) and
[Media types](../core/sender/media/textures.md).

On shutdown, drop every session and the `Nictus` instance before calling
`nictus_core::shutdown()`. Do not call `shutdown()` while a session or
encoder-owned texture is still alive.

Non-Rust C and C++ applications should use the ABI v5 declarations in
`core/sender/include/nictus.h`: create one runtime for the selected adapter
LUID, create raw sessions, bind shared textures and fences, and forward typed
callbacks. Unreal projects should use the `NictusCore` Plugin instead of
reimplementing this ABI.

### 3. Browser receiver

The browser SDK is the receiver side of the same signaling contract. It needs
two application-owned inputs: a signaling provider and a canvas provider.

```ts
import { MediaSessionConfig, Nictus } from "@nictus/core";

const host = document.querySelector<HTMLElement>("#stream-host");
if (!host) {
    throw new Error("missing stream host");
}

const nictus = new Nictus();
const session = await nictus.createMediaSession(
    new MediaSessionConfig({
        output: () => {
            const canvas = document.createElement("canvas");
            host.append(canvas);
            return canvas;
        },
        audioEnabled: true,
        inputElement: host,
    }),
    {
        createSession: async (input) => {
            // Application-defined: connect input to the remote peer and
            // return the session metadata plus the remote output stream.
            return openYourSignalingTransport({
                sessionId: "application-session",
                input,
            });
        },
    },
);

await session.start();
```

Your provider must return:

- the session ID and the ICE servers supplied by the sender's signaling
  backend;
- an `output` stream that yields remote `Signal` values to the receiver.

The `input` stream passed to `createSession` contains local offers, answers,
and ICE candidates. The provider sends those values to the remote sender. The
canvas provider may be asynchronous and the application owns mounting and
removing the returned canvas.

For fullscreen remote input, request Keyboard Lock and fullscreen from the same
user gesture:

```ts
const keyboardLock = session.media.lockKeyboard();
await host.requestFullscreen();
await keyboardLock;
```

`Ctrl + Shift + M` is reserved as the receiver's emergency capture-release
shortcut: it releases remote input, Pointer Lock, Keyboard Lock, and fullscreen.
See [Browser SDK](../core/receiver/sdk/session.md) and
[browser input](../core/receiver/input/input.md).

### 4. Unreal Engine: install the Plugins

Build the repository distribution first:

```powershell
node build.ts build
```

The installable packages are written to:

```text
dist/plugins/unreal/NictusCore
dist/plugins/unreal/NictusAgentBridge
```

For a project that owns its own signaling, copy only `NictusCore` into:

```text
<Project>/Plugins/NictusCore
```

For an Agent-launched game, copy both:

```text
<Project>/Plugins/NictusCore
<Project>/Plugins/NictusAgentBridge
```

`node build.ts build` stages the Plugin packages but does not run
UnrealBuildTool. Rebuild the Unreal editor or game target after copying or
updating a Plugin.

Enable the Plugins in the `.uproject`:

```json
{
    "Name": "NictusCore",
    "Enabled": true,
    "SupportedTargetPlatforms": ["Win64"]
}
```

Add the module to the game module's `Build.cs`:

```csharp
PublicDependencyModuleNames.Add("NictusCore");
```

Add `NictusAgentBridge` to `PublicDependencyModuleNames` as well when using
the Agent-managed path, and add a second Plugin entry for it in the
`.uproject`. Both Plugins are Win64-only and require the D3D12 RHI.

### 5. Unreal Engine: own the runtime and create a session

Create one runtime on the Unreal RHI adapter. Core's D3D11 device must be on
the same adapter as the D3D12 render device whose resources it opens:

```cpp
#include "ID3D12DynamicRHI.h"
#include "NictusCore/Runtime.h"

ID3D12Device *Device = GetID3D12DynamicRHI()->RHIGetDevice(0);
const LUID Adapter = Device->GetAdapterLuid();

FNictusCoreRuntime Runtime;
FString Error;
if (!Runtime.Initialize(Adapter.LowPart, static_cast<int32>(Adapter.HighPart), Error))
{
    UE_LOG(LogTemp, Error, TEXT("Failed to initialize Nictus Core: %s"), *Error);
}
```

The runtime owns the process-level sender runtime. It does not own a session
or signal delivery. Create `FNictusCoreRawSession` with the settings supplied
by your signaling layer:

```cpp
#include "NictusCore/RawSession.h"

FNictusCoreRawSessionConfig Config;
Config.Session.Id = TEXT("game-session");
Config.Session.Video.Codec = ENictusCoreVideoCodec::AVC;
Config.Session.Video.Width = 1920;
Config.Session.Video.Height = 1080;
Config.Session.Video.Fps = 60;
Config.Session.Video.MinBitrateKbps = 2'000;
Config.Session.Video.BitrateKbps = 8'000;
Config.Session.Video.MaxBitrateKbps = 12'000;
Config.bAudioEnabled = true;
Config.bActiveOffer = false;

FNictusCoreRawSession Session;
if (!Session.Initialize(Runtime, Config, Error))
{
    UE_LOG(LogTemp, Error, TEXT("Failed to create Nictus session: %s"), *Error);
}
```

For a direct integration, forward SDP and ICE both ways:

- values emitted as `NictusCoreEventSignal` from `Session.OnEvent` go to your
  remote signaling transport;
- remote `FNictusCoreSignal` values go to `Session.ReceiveSignal`.

Use `FNictusCoreViewportVideo` to capture the final composed Unreal viewport
after scene rendering and UMG composition:

```cpp
#include "NictusCore/ViewportVideo.h"

FNictusCoreViewportVideo ViewportVideo;
ViewportVideo.Initialize(
    Session,
    Config.Session.Video.Width,
    Config.Session.Video.Height,
    Config.Session.Video.Fps,
    Error);
```

`FNictusCoreViewportVideo::Initialize` requests the session resolution and
silently discards frames until the final back buffer reaches that size. The
Plugin's `FNictusCoreRawSession::InitializeSharedVideo` and `SubmitTexture`
remain available when the game wants to submit a render target directly.

The Plugin does not inject input into Slate. Handle
`NictusCoreEventInput` from `Session.OnEvent` in the game module and publish
the host cursor with `Session.PublishHostCursorVisibility`. Audio is submitted
as 48 kHz stereo float32 blocks of exactly 960 samples (10 ms) through
`Session.SubmitAudio`. Audio capture and Slate input routing remain
application-owned.

### 6. Unreal Engine: Agent-managed game

When the game should be launched by Nictus Agent, add `NictusAgentBridge` and
let the bridge receive the session configuration and signaling stream from the
Agent:

```cpp
#include "NictusAgentBridge/Bridge.h"

FNictusAgentBridge Bridge;

Bridge.OnDisconnected.AddLambda([](const FString &Reason)
{
    UE_LOG(LogTemp, Warning, TEXT("Nictus Agent disconnected: %s"), *Reason);
});

const bool bStarted = Bridge.Start(
    Runtime,
    [](const FString &SessionId,
       const FNictusCoreRawSessionConfig &BridgeConfig,
       FNictusCoreRawSession &Session,
       FString &OutError)
    {
        // Register Session.OnEvent, viewport capture, audio, input, and cursor
        // handlers here. Use BridgeConfig for the negotiated settings.
        return true;
    },
    Error);
```

The Agent launches the game, correlates the Named Pipe client by PID, and sends
the session configuration. The initializer runs on the game thread and must
return only after all game-side media hooks are ready. The bridge owns the
pipe and relays signaling; the game still owns Core media and input wiring.
`FNictusCoreViewportVideo` issues the requested render-resolution change during
initialization and silently discards non-matching frames until Unreal finishes
resizing, so the game thread must not block waiting for the resize.

For the packaged game, configure the Agent with the Shipping executable.
Resolution belongs to each session request, not to the launch arguments:

```json
{
    "type": "game",
    "name": "MyGame",
    "executable": "C:/Games/MyGame/Binaries/Win64/MyGame-Win64-Shipping.exe",
    "arguments": ["-RenderOffscreen"],
    "audio": true,
    "capabilities": {
        "codecs": ["avc", "av1"],
        "resolutions": ["1920x1080", "1280x720"],
        "frameRates": [60, 30],
        "bitrateKbps": [3000, 5000, 8000]
    }
}
```

The frame rate, resolution, codec, bitrate range, and audio flag in this
configuration must be supported by the game's own capture/audio hooks.

See [Nictus Core Unreal Plugin](../core/sender/unreal.md) and
[Nictus Agent Bridge Unreal Plugin](../core/sender/unreal-agent-bridge.md)
for the full ABI and transport contract.

## Collaborators

| Integrator                     | Sender side                                      | Receiver side                              |
| ------------------------------ | ------------------------------------------------ | ------------------------------------------ |
| Native application             | `Nictus` and `MediaSession`                      | `@nictus/core` `Nictus` and `MediaSession` |
| Unreal game with own signaling | `FNictusCoreRuntime` and `FNictusCoreRawSession` | Browser receiver, or any signaling peer    |
| Unreal game launched by Agent  | `FNictusAgentBridge` plus `NictusCore`           | Console or another Agent-managed client    |
| Signaling transport            | `MediaSessionSignaling`                          | `MediaSessionProvider`                     |
| Engine media hooks             | Viewport video, audio capture, and input router  | Property of the game module                |

## Invariants and Failure Handling

- Core does not create a signaling transport, discovery service, or UI for the
  embedding application.
- A browser receiver creates the offer in the current reference flow; a sender
  using that flow sets `active_offer` or `bActiveOffer` to `false`.
- D3D11 Unreal projects are unsupported by the shared-texture Plugin path.
- The Unreal Core runtime must be created on the same adapter LUID as the RHI
  device whose textures it will open.
- The Unreal viewport Plugin requests the session resolution when a session
  starts and silently drops frames until the final back buffer matches it.
- Input handler installation must happen before negotiation for the native
  source-agnostic path; the Unreal Plugin forwards input only after the game
  handles `NictusCoreEventInput`.
- Audio submitted through the Unreal raw session must be 48 kHz stereo float32
  in exact 10 ms blocks (960 samples per call).
- Drop sessions before `nictus_core::shutdown()` and before destroying the
  Unreal runtime.
- Gateway, Broker, and Agent types are not allowed to leak into Core or the
  Unreal Plugins.

## Change Checklist

```powershell
yarn check:build
cargo check -p nictus-core
yarn workspace @nictus/core typecheck
git diff --check
```

Runtime validation requires a real Windows D3D11 encoder, an Unreal D3D12
project, a browser with WebGPU and WebRTC, and a signaling peer (the Console
application or your own transport). Do not treat compilation as proof that
texture sharing, audio sync, or input routing works at runtime.

## Related Documents

- [Documentation index](../README.md)
- [Build guide](../build.md)
- [Native sender SDK](../core/sender/sdk/README.md)
- [Native MediaSession](../core/sender/sdk/media-session.md)
- [Browser receiver SDK](../core/receiver/sdk/README.md)
- [Nictus Core Unreal Plugin](../core/sender/unreal.md)
- [Nictus Agent Bridge Unreal Plugin](../core/sender/unreal-agent-bridge.md)
- [Agent reference application](apps/agent.md)
- [Console reference application](apps/console.md)
