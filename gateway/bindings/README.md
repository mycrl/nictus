# Gateway bindings

The native library is `nictus_gateway`. It exposes the agent role through the
stable C ABI in `c/include/nictus/gateway.h`; C++ and C# wrappers build on that
ABI. Console support is provided separately by the WebAssembly package.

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

## C++

Add both include roots:

```text
gateway/bindings/c/include
gateway/bindings/cpp/include
```

Implement `nictus::gateway::Observer` and keep it alive until the RAII
`nictus::gateway::Agent` is destroyed:

```cpp
#include <nictus/gateway.hpp>

class TransportObserver final : public nictus::gateway::Observer
{
public:
    void on_event(const nictus::gateway::Event& event) override
    {
        // Event payload views are callback-scoped. Copy data before returning.
    }

    nictus::gateway::Status on_transport_send(
        std::span<const std::byte> data) override
    {
        // Copy data into the application's WebSocket write queue.
        return NictusGatewayStatusOk;
    }
};

TransportObserver observer;
nictus::gateway::Agent agent(observer);
agent.start();
```

The C++ wrapper contains C++ exceptions inside callback thunks. An exception
from `on_transport_send` becomes `InternalError`; an exception from `on_event`
is swallowed at the ABI boundary.

## C#

Add `csharp/NictusGateway.cs` to the application and enable unsafe code for
zero-copy input spans. Implement `IGatewayAgentObserver`:

```csharp
using Nictus.Gateway;

sealed class TransportObserver : IGatewayAgentObserver
{
    public void OnEvent(GatewayEvent value)
    {
        // GatewayEvent already contains managed copies of callback data.
    }

    public GatewayStatus OnTransportSend(ReadOnlySpan<byte> data)
    {
        // Copy data into the application's WebSocket write queue.
        return GatewayStatus.Ok;
    }
}

using var agent = GatewayAgent.Create(new TransportObserver());
agent.Start();
```

The C# wrapper copies every event into immutable managed memory and roots the
observer through `GCHandle`. Managed exceptions never cross the native
callback boundary.

Copy `nictus_gateway.dll` beside the native application output.

## Rust

Rust callers implement `gateway::Transport` with `receive` and `send`, then pass
it to `GatewayConnection::client` or `GatewayConnection::server`. Gateway owns
yamux, protorpc stream creation, incoming stream routing, and shutdown. Rust
callers never implement a protorpc transport directly.

## WebAssembly

WASM uses the JavaScript event-loop implementation in
`src/exports/console.rs` through the `@nictus/gateway` package.
