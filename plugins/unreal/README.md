# Nictus Unreal Engine Plugins

The Unreal integration is split into two independent Plugins:

```text
NictusCore/
  NictusCore.uplugin
  Source/NictusCore/       Nictus Core sender ABI wrapper

NictusAgentBridge/
  NictusAgentBridge.uplugin
  Source/NictusAgentBridge/  Agent bridge adapter
```

`NictusCore` is the general-purpose sender Plugin. It wraps runtime/session
lifecycle, signaling, D3D12 shared video, audio, cursor state, and remote input
events. It has no dependency on the Agent.

`NictusAgentBridge` depends on `NictusCore`. It adapts the C ABI exported by
the Rust `crates/agent-bridge` library so games launched by an Agent can open
one Core session. The Rust library owns the Named Pipe, framing, handshake, and
worker thread. Neither Plugin carries Gateway or Broker types.

The repository build stages two installable Plugin directories under
`dist/plugins/unreal`. Copy both directories into an Unreal project's `Plugins`
directory when bridge integration is needed. Copy only `NictusCore` when the
application owns its own signaling transport.
