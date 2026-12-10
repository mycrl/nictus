# Nictus Gateway for Unity

`com.nictus.gateway` is the Unity UPM package for the native Nictus gateway
agent.

## Requirements

- Unity 2022.3 or newer
- Windows x64 Editor and Standalone
- A WebSocket implementation owned by the application

## Usage

Add the package as a local dependency:

```json
{
    "dependencies": {
        "com.nictus.gateway": "file:../../gateway/bindings/unity"
    }
}
```

Create one `GatewayAgentDispatcher` and keep it alive for the connection
lifetime. Events are delivered on the Unity main thread. The transport handler
runs on a native thread and must only enqueue bytes for the WebSocket writer.

```csharp
GatewayAgentDispatcher dispatcher = GatewayAgentDispatcher.Create(
    "Nictus Gateway",
    data => GatewayStatus.Ok);

dispatcher.EventReceived += value =>
{
    // Unity APIs may be used here.
};

dispatcher.StartAgent();
```

The package is configured for the Windows x86_64 native plugin.
