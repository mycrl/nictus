# Unreal Sender Plugin

> The Unreal plugin packages the source-agnostic Nictus sender behind a stable C ABI and a D3D12 shared texture ring; it is not a Gateway Agent.

## Read This When

Read this page before changing the Unreal plugin layout, native sender ABI,
engine shared-texture synchronization, or Unreal package staging.

## Responsibilities

The plugin provides:

- `FNictusCoreRuntime`, an owner for one process-level sender runtime and its
  shared D3D11 device;
- `FNictusCoreSession`, an asynchronous media session with game-thread event
  dispatch;
- a D3D12 copy ring for engine render targets and one shared synchronization
  fence;
- C++ entry points for signaling, video, fixed-size audio blocks, remote input
  events, and host cursor visibility;
- a UBT module that links `nictus-core.lib` and stages its runtime DLLs.

It intentionally excludes desktop capture, USB/IP injection, Gateway, Broker,
Agent discovery, Unity, and any receiver path.

## Source Map

| Component                 | Entry point                                                        | Responsibility                                                |
| ------------------------- | ------------------------------------------------------------------ | ------------------------------------------------------------- |
| Rust C ABI                | `core/sender/src/ffi/`                                             | Typed ABI, lifecycle, signaling, shared texture and audio      |
| Public C header           | `core/sender/include/nictus.h`                                     | Stable binary contract and ABI layout                         |
| Shared texture ring       | `plugins/unreal/Native/include/nictus/d3d12-shared-ring.h`          | D3D12 copy slots and cross-API fence synchronization          |
| Raw C++ wrapper           | `plugins/unreal/Source/NictusCore/Public/NictusCore/RawCore.hpp` | RAII handles and borrowed native event view         |
| Unreal runtime            | `plugins/unreal/Source/NictusCore/Public/NictusCore/Runtime.h`   | Adapter selection and SDK lifetime                  |
| Unreal session            | `plugins/unreal/Source/NictusCore/Public/NictusCore/Session.h`   | Engine frame submission and game-thread dispatch    |
| UBT module                | `plugins/unreal/Source/NictusCore/NictusCore.Build.cs` | Native header, import library, and runtime staging            |
| Distribution staging      | `scripts/distribution/unreal.js`                                  | Header/library/DLL layout and import-library generation       |

## Design

### Dependency direction

```text
Unreal game module
  -> NictusCore plugin
    -> C ABI
      -> nictus-core session
        -> codec + graphics + streamer
```

The plugin does not reference Gateway types. Offers, answers, and ICE
candidates use typed C ABI structures that mirror the core signaling values.
Applications map their control-plane messages at the composition boundary.

### Graphics bridge

Unreal normally owns a D3D12 device while Nictus Core retains one D3D11 device.
The plugin creates a persistent ring of shared BGRA8 D3D12 textures plus one
shared fence. Core opens those handles with `ID3D11Device1` and `ID3D11Device5`
on the matching adapter, waits on the shared fence, converts into a reusable
NV12 slot, and submits the resulting `VideoFrame`.

The runtime LUID must match the Unreal RHI adapter. Automatic adapter selection
is available for tests, but not for sharing an engine resource on another GPU.

### Command and callback threading

All session operations enter a bounded queue and execute on one Rust worker
thread. Native state, signal, input, error, and release callbacks may arrive on
that worker or a WebRTC thread. The C++ session copies every borrowed payload
into an `EQueueMode::Mpsc` queue, then the Unreal core ticker dispatches a
game-thread `OnEvent` broadcast.

## Implementation

1. `FNictusCoreRuntime::Initialize` creates a native runtime using either the
   explicit engine LUID or automatic adapter selection.
2. `FNictusCoreSession::Initialize` converts the Unreal session configuration
   into borrowed C ABI structures and starts the asynchronous worker.
3. `InitializeSharedVideo` creates the D3D12 ring and binds its shared handles
   to the core session.
4. `SubmitTexture` records a `CopyResource`, waits for the engine source fence,
   returns the ring wait/release values, and queues conversion and encoding.
5. Core emits `TextureReleased`; the plugin returns the slot before forwarding
   the event to the game module.
6. `PublishHostCursorVisibility` sends cursor state over the browser input
   channel so the browser can switch between absolute and relative pointer
   modes without engine-side input injection. The worker emits changes
   immediately and repeats the latest value once per second for late channels.

The build stages source, headers, `nictus-core.lib`, renamed
`nictus-core.dll`, and the four FFmpeg runtime DLLs under
`dist/plugins/unreal/NictusCore`.

## Collaborators

| Consumer                 | Contract                                                                 |
| ------------------------ | ------------------------------------------------------------------------ |
| Unreal game module       | Creates the runtime/session, submits render targets and audio, maps input |
| Unreal RHI               | Supplies the native D3D12 device, resource state, queue fence, and LUID   |
| Core session             | Owns WebRTC, signaling state, conversion slots, and encoding             |
| Core input channel       | Forwards host cursor visibility and delivers browser keyboard/mouse data  |
| Distribution build       | Generates the import library and stages the installable plugin directory  |

## Invariants and Failure Handling

- The plugin has no Gateway, Agent, Broker, desktop-capture, or Unity dependency.
- Runtime creation owns process initialization; the final runtime/session owner
  shuts Core down.
- Render and game threads never receive pointers into native event storage.
- Shared texture dimensions and format must match the session video settings.
- Every accepted shared slot is returned through `TextureReleased`; rejected
  submissions are cancelled by the plugin.
- `Close` and session destruction wait for the native worker and callbacks.
- D3D11 Unreal projects are out of scope until a separate shared-texture bridge
  is designed.

## Change Checklist

```powershell
cargo check -p nictus-core
node build.js build --debug --skip-console
```

The first command validates the Rust C ABI. A full Unreal compile and a
D3D12/D3D11 cross-adapter runtime test require an Unreal project and a real
graphics device, so they are not part of the repository build.

## Related Documents

- [Native sender overview](overview.md)
- [Source-agnostic media session](sdk/media-session.md)
- [Shared graphics](graphics/graphics.md)
- [Build guide](../../build.md)
