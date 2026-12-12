# Console

> The Console is a browser application that discovers Agents through Gateway, opens SDK-managed sessions, supplies application-owned output elements, and presents real media and statistics.

## Read This When

Read this page before changing Console routes, stream URL parameters, Gateway reconnect behavior, output ownership, controls, or session UI.

## Responsibilities

- Display live Agents from Gateway.
- Respect Agent codec, resolution, and frame-rate capabilities.
- Navigate to a stream session with explicit settings.
- Create Gateway and `@nictus/core` runtime objects.
- Supply the canvas or video element requested by the SDK.
- Attach input, audio, fullscreen, and statistics controls.
- Close sessions and transport resources when leaving the page.

## Source Map

| Item                          | Path                                             |
| ----------------------------- | ------------------------------------------------ |
| Application routes            | `apps/console/src/App.tsx`                       |
| Gateway runtime and reconnect | `apps/console/src/services/gateway.ts`           |
| Agent discovery page          | `apps/console/src/pages/Agents.tsx`              |
| Stream page                   | `apps/console/src/pages/Stream.tsx`              |
| Stream controls               | `apps/console/src/components/StreamControls.tsx` |
| Statistics overlay            | `apps/console/src/components/StreamStats.tsx`    |

## Design

### Configuration Model

The Console has no persistent server-side configuration file. Configuration is
split between:

- The Broker origin that served the application.
- Agent capabilities returned by Gateway.
- Stream URL query parameters.
- In-page controls.

### Browser Endpoints

The browser uses the same origin as the Broker:

```text
HTTP  /api/console/stream -> WS
HTTPS /api/console/stream -> WSS
```

No separate Console signaling endpoint is required.

### Stream URL Parameters

| Parameter  | Values or meaning                |
| ---------- | -------------------------------- |
| `agent`    | Selected Agent ID                |
| `codec`    | `h264`, `hevc`, or `av1`         |
| `renderer` | `auto`, `webgpu`, or `video`     |
| `width`    | Positive output width            |
| `height`   | Positive output height           |
| `fps`      | Positive frame rate              |
| `bitrate`  | Positive bitrate ceiling in kbps |

Example:

```text
/stream?agent=<id>&codec=h264&renderer=auto&width=1920&height=1080&fps=60&bitrate=12000
```

The Agent page generates this URL only from capabilities advertised by the
selected Agent.

### Runtime Settings

The Stream page sets:

```ts
new MediaSessionConfig({
    audioEnabled: true,
    output,
    inputElement: outputContainer,
    renderBackend: request.renderBackend,
});
```

The SDK owns media binding, WebRTC, input behavior, jitter buffering, and
statistics. The React page owns DOM mounting and lifecycle.

## Implementation

### Gateway Connection

`GatewayRuntime`:

- Creates the Console WebSocket transport.
- Creates the WASM Gateway and `Nictus` SDK instance.
- Subscribes to Agent events while discovery listeners exist.
- Reconnects with bounded exponential backoff.
- Replaces stale Gateway and session-service instances if the transport closes.

Local outbound WebSocket bytes are queued until the socket opens.

### Agent Discovery

The Agents page consumes `AgentList`, `AgentOnline`, `AgentUpdated`,
`AgentOffline`, and `SnapshotUpdated` events. It also queries active sessions to
prevent connecting to an already occupied Agent.

Snapshot bytes are displayed through object URLs, and previous URLs are revoked
when Agents disappear or snapshots are replaced.

### Stream Creation

The Stream page:

1. Parses and validates query parameters.
2. Creates the output provider.
3. Opens a `MediaSession`.
4. Calls `session.start()`.
5. Attaches state, host-cursor, pointer-capture, audio, error, and close
   listeners.
6. Subscribes to real `StreamStats`.
7. Closes the session and removes generated elements on unmount.

### Renderer Selection

The `renderer` query value becomes `renderBackend`:

- `auto`: WebGPU when available, native video otherwise.
- `webgpu`: require a canvas and WebGPU.
- `video`: use the native video path.

The output provider creates only the element requested by the SDK.

### Browser Input

The Console attaches input to its output container. Remote control starts only
after the user enables it. The SDK presents host cursor visibility and Pointer
Lock state through media events.

## Collaborators

| Collaborator      | Interaction                                                   |
| ----------------- | ------------------------------------------------------------- |
| Broker            | Serves assets and Console Gateway WebSocket                   |
| `@nictus/gateway` | Discovery, session parameters, signaling stream, Agent events |
| `@nictus/core`    | Media session, renderer, input, audio, statistics, jitter     |
| Agent             | Sends media and receives Console input over WebRTC            |

## Invariants and Failure Handling

- Discovery and stream choices use real Agent capabilities.
- The Console does not invent codecs, resolutions, frame rates, or statistics.
- The application owns output DOM lifecycle; the SDK owns media binding.
- Input remains disabled until explicitly enabled by the user.
- Session creation failure removes generated output elements.
- Reconnect stops when there are no discovery listeners or the runtime closes.
- HTTPS automatically selects WSS for the Console signaling socket.

## Change Checklist

```powershell
yarn workspace @nictus/core typecheck
yarn build:console
```

Browser rendering, Pointer Lock, audio autoplay, reconnect, and codec behavior
require validation by the user.

## Related Documents

- [Broker](broker.md)
- [Browser MediaSession](../../core/receiver/sdk/session.md)
- [Browser render backends](../../core/receiver/render/backend.md)
- [Browser input](../../core/receiver/input/input.md)
