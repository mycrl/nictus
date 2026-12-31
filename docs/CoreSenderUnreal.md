# Nictus Core Unreal Plugin

> The standalone `NictusCore` Unreal Plugin wraps the current raw sender ABI and
> D3D12 shared-texture path without owning any Agent bridge behavior.

## Read This When

Read this page before changing the `NictusCore` Plugin layout, C++ wrapper,
UnrealBuildTool rules, shared-texture integration, or native package staging.

## Responsibilities

The `NictusCore` Plugin provides:

- `FNictusCoreRuntime`, an owner for one process-level sender runtime and its
  shared D3D11 device;
- `FNictusCoreRawSession`, an asynchronous raw media session with copied
  game-thread event dispatch;
- `FNictusCoreViewportVideo`, an optional final-back-buffer binding that copies
  the composed Unreal viewport into shared textures on the engine command queue;
- a D3D12 copy ring for engine render targets and one shared synchronization
  fence;
- typed C++ entry points for min/target/max bitrate settings, local-offer or
  remote-offer negotiation, signaling, video, fixed-size audio blocks, remote
  input events, and host cursor visibility;
- UBT rules that link `nictus-core.lib`, stage `nictus-core.dll` and FFmpeg,
  and validate the runtime ABI version before creating a native runtime.

It intentionally excludes Agent launch or process supervision, Named Pipe or
JSON transport, Gateway, Broker, desktop capture, input injection, Unity, and
any receiver path.

## Source Map

| Component             | Entry point                                                                     | Responsibility                                                 |
| --------------------- | ------------------------------------------------------------------------------- | -------------------------------------------------------------- |
| Rust C ABI            | `core/sender/src/ffi/`                                                          | Runtime, session, signaling, texture, and audio                |
| Public C header       | `core/sender/include/nictus.h`                                                  | ABI v5 binary contract and layouts                             |
| Shared texture ring   | `plugins/unreal/NictusCore/Native/include/nictus/d3d12-shared-ring.h`           | D3D12 copy slots and shared-fence synchronization              |
| Final viewport output | `plugins/unreal/NictusCore/Source/NictusCore/Public/NictusCore/ViewportVideo.h` | Slate back-buffer capture on the Unreal D3D12 queue            |
| Raw C++ wrapper       | `plugins/unreal/NictusCore/Source/NictusCore/Public/NictusCore/RawCore.hpp`     | ABI validation, RAII handles, and borrowed event view          |
| Unreal runtime        | `plugins/unreal/NictusCore/Source/NictusCore/Public/NictusCore/Runtime.h`       | Adapter selection and SDK lifetime                             |
| Unreal raw session    | `plugins/unreal/NictusCore/Source/NictusCore/Public/NictusCore/RawSession.h`    | Engine frame submission and game-thread dispatch               |
| UBT module            | `plugins/unreal/NictusCore/Source/NictusCore/NictusCore.Build.cs`               | Native headers, import library, and runtime staging            |
| Plugin descriptor     | `plugins/unreal/NictusCore/NictusCore.uplugin`                                  | One Runtime module without an Agent dependency                 |
| Distribution staging  | `build.ts`                                                                      | Native header/library/DLL layout and import-library generation |

## Design

### Dependency direction

```text
Unreal game module
  -> NictusCore Plugin
    -> C ABI v5
      -> nictus-core raw session
        -> media session + codec + graphics + RTC
```

Core does not know about an Agent. An optional second Plugin,
[`NictusAgentBridge`](CoreSenderUnrealAgentBridge.md), depends on `NictusCore` and adds
the Agent-controlled path without becoming a dependency of Core.

### Negotiation ownership

`FNictusCoreRawSessionConfig::bActiveOffer` selects which peer creates the
initial WebRTC offer:

- `true` makes Core emit a local offer as part of session creation;
- `false` makes Core wait for and answer a remote offer delivered through
  `ReceiveSignal`.

Initialization starts the signaling worker. ABI v5 has no separate `Start`
operation. This matches the current `MediaSessionConfig` semantics used by the
Agent and keeps offer-role selection in configuration.

### Graphics bridge

Unreal normally owns a D3D12 device while Nictus Core retains one D3D11 device.
The Plugin creates a persistent ring of shared D3D12 textures using the
viewport's actual `PF_B8G8R8A8` or `PF_A2B10G10R10` format. Core owns the
matching D3D11 shared fence and exposes its NT handle; the Plugin opens that
handle through `ID3D12Device::OpenSharedHandle`. Core waits for frame-ready
values and signals release values from D3D11, while the Unreal D3D12 queue only
signals frame-ready values. Core opens the texture handles through its D3D11
device on the matching adapter, converts into a reusable NV12 pool entry, and
publishes the resulting `VideoFrame`.

The runtime LUID must match the Unreal RHI adapter. Automatic adapter selection
is available for applications that are not sharing engine resources.

`FNictusCoreViewportVideo` is the game-oriented path for the final Unreal
image. It subscribes to Slate after scene rendering, post-processing, and UMG
composition, copies the back buffer on Unreal's D3D12 command queue, and
signals Core through a shared fence. The fence signal is enqueued as an RHI
lambda after the copy command, because the Slate present callback still holds
the immediate command list in recording state without an active D3D12 context.
Unlike the general manual texture API, it does not create a second D3D12 queue.
At session startup the Plugin asks Unreal to switch the game viewport to the
session resolution when the current extent differs. Frames whose final
back-buffer dimensions do not match are silently discarded until the resize
completes; this path does not scale them. Shared slots are created lazily from
the first matching presented back buffer rather than from
`FSceneViewport::GetRenderTargetTexture()`, which remains empty for
`-RenderOffscreen` viewports during startup.

### Command and callback threading

All session operations enter a bounded queue and execute on one Rust session
worker. Native callbacks may arrive on that worker or a WebRTC thread. The C++
session copies every borrowed payload into an `EQueueMode::Mpsc` queue, and the
Unreal ticker dispatches a game-thread `OnEvent` broadcast.

## Implementation

1. `FNictusCoreRuntime::Initialize` validates ABI v5 and creates a native
   runtime on the explicit engine LUID or an automatically selected adapter.
2. `FNictusCoreRawSession` converts Unreal configuration, including all three
   bitrate values and `bActiveOffer`, into borrowed C ABI structures.
3. Native session creation starts the raw-session worker. Core either emits a
   local offer or starts waiting for remote signals according to
   `bActiveOffer`.
4. `ReceiveSignal` copies typed SDP or ICE values into Core's remote-signal
   queue.
5. `InitializeSharedVideo` creates the D3D12 ring and binds its shared fence
   and texture handles to Core.
6. `SubmitTexture` copies the source, restores its state, returns the source
   copy-completion fence, and queues shared-slot conversion.
7. Core emits `TextureReleased`; the wrapper returns the slot before forwarding
   the event to the game module.
8. `SubmitAudio` forwards exactly 960 interleaved stereo float32 samples, and
   `PublishHostCursorVisibility` updates the browser input mode.

The build stages only `dist/plugins/unreal/NictusCore`, containing source,
headers, `nictus-core.lib`, `nictus-core.dll`, and the four FFmpeg runtime DLLs.

## Collaborators

| Consumer            | Contract                                                                    |
| ------------------- | --------------------------------------------------------------------------- |
| Unreal game module  | Creates the runtime/session and submits engine-owned media and input events |
| Unreal RHI          | Supplies device, resource state, queue fence, and matching adapter LUID     |
| Core raw session    | Owns WebRTC, signaling state, conversion, and encoding                      |
| `NictusAgentBridge` | Depends on this Plugin only to create game-owned sessions                   |
| Distribution build  | Generates the import library and stages the installable Plugin              |

## Invariants and Failure Handling

- `NictusCore` has no Agent, Gateway, Broker, desktop-capture, or Unity
  dependency.
- Runtime creation rejects a mismatched `nictus_core_get_abi_version()`.
- Configuration and signal strings are copied before native calls return.
- Render and game threads never receive pointers into native event storage.
- Shared-ring dimensions are fixed by `InitializeSharedVideo`; Core converts
  the viewport-format input to NV12 at the session output resolution.
- Every accepted slot is returned through `TextureReleased`; rejected
  submissions are cancelled by the wrapper.
- The caller honors the returned ring fence before reusing a source resource.
- `Close` and destruction wait for the native worker and active callbacks.
- D3D11 Unreal projects are out of scope until a separate shared-texture path
  is designed.

## Change Checklist

```powershell
cargo check -p nictus-core
npm run check:build
node build.ts build --debug --skip-console
git diff --check
```

The repository build stages the Plugin but does not run UnrealBuildTool. Compile
a project that enables the Plugin to verify Unreal headers and linkage. A
D3D12/D3D11 shared-texture runtime test requires an actual Unreal project and
graphics device.

## Related Documents

- [Native sender overview](CoreSenderOverview.md)
- [Unreal Agent bridge](CoreSenderUnrealAgentBridge.md)
- [Source-agnostic media session](CoreSenderSdkMediaSession.md)
- [Shared graphics](CoreSenderGraphics.md)
- [Build guide](Build.md)
