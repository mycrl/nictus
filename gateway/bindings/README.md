# Gateway bindings

The native library is `nictus-gateway.dll`. It exposes the agent role through the
stable C ABI in `include/nictus/gateway.h`. Engine-specific wrappers are shipped
as an Unreal Plugin and a Unity UPM package. Console support is provided
separately by the WebAssembly package.

The shared `include/nictus/gateway.h` header is the integration point for
the Unreal and Unity native plugins.

## Responsibility boundary

Gateway owns:

- yamux multiplexing
- protorpc stream creation
- agent registration and heartbeat requests
- session signaling lifecycle
- incoming stream routing

The application owns:

- the physical WebSocket connection
- reconnect and authentication policy
- binary transport buffering
- media capture and WebRTC peer connections through nictus-core

The native binding does not carry media frames. Its transport consists of SDP,
ICE, request, and session-control messages.

## Transport lifecycle

1. Open the physical WebSocket connection.
2. Create an `Agent`/`GatewayAgent` with an observer.
3. Start the native handle.
4. For every inbound WebSocket Binary message, call `receive`.
5. For every outbound callback chunk, enqueue one WebSocket Binary message.
6. Report transport closure when the WebSocket closes.
7. Close and dispose the native handle.

Input messages must be replayed in network receive order. Outbound chunks must
be sent in callback order. Gateway internally concatenates inbound chunks into a
stream, so the original WebSocket message boundary has no protocol meaning.

## Threading and callback lifetime

- Only one thread may call `receive` at a time.
- Gateway serializes observer callbacks.
- Callbacks may run on internal native worker threads, not a UI thread.
- Event payloads and transport spans are borrowed until the callback returns.
- Copy data before returning when it must outlive the callback.
- Return quickly from `on_transport_send`; blocking stalls control traffic.
- Do not call `close` or `dispose` from the same agent's callback.

## Backpressure

`on_transport_send` may return `WouldBlock` or `QueueFull`. Gateway then retains
the current chunk and every later chunk in order. After the application's write
queue accepts more data, call `resume_transport`.

```text
on_transport_send:
    if writeQueue.tryEnqueue(data):
        return Ok
    pendingResume = true
    return QueueFull

writeQueue.onCapacity:
    if pendingResume:
        pendingResume = false
        agent.resume_transport()
```

If `receive` returns `QueueFull`, gateway accepted no bytes from that call. Retry
the exact same byte range before reading another WebSocket message.

## Request and event flow

Every successful submission returns a non-zero request identifier:

- One-shot operations finish with `RequestCompleted`.
- `serve_sessions` emits `RequestCompleted` when serving becomes active.
- Sessions then emit `SessionOpened`, `SessionSignal`, and `SessionClosed`.
- `serve_sessions` ends with `StreamClosed`.

Request and session identifiers are opaque native tokens. They are unique for
the handle lifetime and are never reused. A JSON `Session.id` is separate from
the numeric native `session_id`.

## Unreal Engine

Copy or reference `gateway/bindings/unreal` as the `NictusGateway` Plugin. The
plugin contains:

- the Unreal runtime module
- a game-thread event dispatcher
- `FNictusGatewayAgent`
- the raw `nictus::gateway::Agent` wrapper
- staged Win64 native headers, import library, and DLL

The Unreal facade copies native events into a thread-safe queue and broadcasts
them on the game thread. `on_transport_send` still runs on a native worker
thread and should only enqueue bytes for the WebSocket writer:

```cpp
#include "NictusGateway/Agent.h"

FNictusGatewayAgent Agent(
    [](TArrayView<const uint8> Data)
    {
        // Copy Data into the application's WebSocket write queue.
        return NictusGatewayStatusOk;
    });

FString Error;
if (!Agent.Initialize(Error))
{
    UE_LOG(LogTemp, Error, TEXT("%s"), *Error);
}

Agent.OnEvent.AddLambda([](const FNictusGatewayEvent& Event)
{
    // Safe to access Unreal objects here.
});
```

`FNictusGatewayAgent::OnEvent` is dispatched from the core ticker on the game
thread. The raw wrapper is available through `GetRawAgent()` for advanced use,
but callers remain responsible for thread affinity.

## Unity

Add `gateway/bindings/unity` through a local UPM dependency:

```json
{
    "dependencies": {
        "com.nictus.gateway": "file:../../gateway/bindings/unity"
    }
}
```

Create a dispatcher with a transport handler:

```csharp
using Nictus.Gateway;

GatewayAgentDispatcher dispatcher = GatewayAgentDispatcher.Create(
    "Nictus Gateway",
    data =>
    {
        // Copy data into the application's WebSocket write queue.
        return GatewayStatus.Ok;
    });

dispatcher.EventReceived += value =>
{
    // Safe to access Unity APIs here.
};

dispatcher.StartAgent();
```

`GatewayAgentDispatcher` copies native events and drains them from `Update` on
the Unity main thread. It owns the native `GatewayAgent` and releases it in
`OnDestroy`. Transport callbacks remain on native threads because they directly
drive WebSocket backpressure handling.

The package includes the x86_64 Win64 native plugin settings and is limited to
Unity Editor and Windows Standalone targets.

## Rust

Rust callers implement `gateway::Transport` with `receive` and `send`, then pass
it to `GatewayConnection::client` or `GatewayConnection::server`. Gateway owns
yamux, protorpc stream creation, incoming stream routing, and shutdown. Rust
callers never implement a protorpc transport directly.

## WebAssembly

WASM uses the JavaScript event-loop implementation in
`src/exports/console.rs` through the `@nictus/gateway` package.
