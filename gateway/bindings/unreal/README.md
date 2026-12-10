# Nictus Gateway for Unreal Engine

`NictusGateway` is the Unreal runtime plugin for the native Nictus gateway
agent. It owns native yamux/protorpc processing and exposes the C ABI through
`FNictusGatewayAgent`.

## Requirements

- Unreal Engine 5
- Windows x64
- WebSocket integration owned by the game or application

## Installation

Copy `NictusGateway` into the project's `Plugins/` directory or add its parent
directory to `AdditionalPluginDirectories`.

The packaged plugin is self-contained:

```text
ThirdParty/Nictus/
  Include/nictus/gateway.h
  Lib/Win64/nictus-gateway.lib
  Bin/Win64/nictus-gateway.dll
```

## Threading

`FNictusGatewayAgent::OnEvent` is broadcast on the Unreal game thread by the
core ticker. The transport-send handler runs on an internal native gateway
thread and should only enqueue bytes for the WebSocket writer.

Do not invoke Unreal objects from the transport-send handler.
