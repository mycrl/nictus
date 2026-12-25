# Console

> The Console is a browser application that discovers Agents through Gateway, opens SDK-managed sessions, supplies application-owned canvases, and presents real media and statistics.

## Read This When

Read this page before changing Console routes, stream URL parameters, Gateway reconnect behavior, output ownership, controls, or session UI.

## Responsibilities

- Display live Agent nodes with optional desktop and game cards.
- Respect the selected desktop or game target's codec, resolution, and
  frame-rate capabilities.
- Navigate to a stream session with explicit settings.
- Create Gateway and `@nictus/core` runtime objects.
- Supply the canvas required by the SDK.
- Attach input, audio, fullscreen, and statistics controls.
- Close sessions and transport resources when leaving the page.

## Source Map

| Item                          | Path                                            |
| ----------------------------- | ----------------------------------------------- |
| Application routes            | `app/console/src/App.tsx`                       |
| Gateway runtime and reconnect | `app/console/src/services/gateway.ts`           |
| Agent discovery page          | `app/console/src/pages/Agents.tsx`              |
| Stream page                   | `app/console/src/pages/Stream.tsx`              |
| Stream controls               | `app/console/src/components/StreamControls.tsx` |
| Statistics overlay            | `app/console/src/components/StreamStats.tsx`    |

## Design

### Configuration Model

The Console has no persistent server-side configuration file. Configuration is
split between:

- The Broker origin that served the application.
- Agent and per-game capabilities returned by Gateway.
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

| Parameter | Values or meaning                |
| --------- | -------------------------------- |
| `agent`   | Selected Agent ID                |
| `target`  | `desktop` or `game`              |
| `game`    | Required when `target=game`      |
| `codec`   | `h264`, `hevc`, or `av1`         |
| `width`   | Positive output width            |
| `height`  | Positive output height           |
| `fps`     | Positive frame rate              |
| `bitrate` | Positive bitrate ceiling in kbps |

Example:

```text
/stream?agent=<id>&target=desktop&codec=h264&width=1920&height=1080&fps=60&bitrate=3000
/stream?agent=<id>&target=game&game=<id>&codec=av1&width=1920&height=1080&fps=60&bitrate=8000
```

The Agent page generates this URL only from the selected desktop or game
target's advertised capabilities. A desktop URL must not include `game`.

### Runtime Settings

The Stream page sets:

```ts
new MediaSessionConfig({
    audioEnabled: true,
    output,
    inputElement: outputContainer,
    asyncFrameProcessors: [new VideoEnhancer()],
});
```

The SDK owns media binding, WebRTC, input behavior, jitter buffering, and
statistics. The React page owns DOM mounting and lifecycle.

The in-page controls include a local enhancement toggle. It calls
`MediaSessionMedia.setVideoEnhancementEnabled` and renders the
`enhancementstatechange` event. This is receiver-only work and sends nothing to
the Agent. The built-in `VideoEnhancer` lazily loads its WGSL shader when
enhancement is first enabled. Disabling bypasses the initialized processor;
enabling again resumes it without loading or initializing the pipeline again.
Applications can tune sharpening, noise suppression, saturation, and vibrance
through `VideoEnhancerOptions`.

`VideoEnhancer` is only one implementation of
`AsyncFrameTextureProcessor`. The renderer receives the ordered processor list
and does not depend on shader-specific behavior.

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

The Agents page consumes `AgentList`, `AgentOnline`, `AgentUpdated`, and
`AgentOffline` events. Each Agent node renders an optional desktop card followed
by its game cards. Game cards show an integration badge; desktop is marked as
the desktop target. Both expose output settings and a stream action.

`Agent.activeSession` drives occupancy. When desktop or one game is active, that
card is marked running and every other card on the same Agent is disabled until
the session closes. The Broker broadcasts `AgentUpdated` whenever occupancy
changes, so multiple open Consoles converge on the same state.

### Stream Creation

The Stream page:

1. Parses and validates query parameters.
2. Creates the output provider.
3. Opens a `MediaSession`.
4. Calls `session.start()`.
5. Attaches state, host-cursor, pointer-capture, audio, enhancement, error, and
   close listeners.
6. Subscribes to real `StreamStats`.
7. Closes the session and removes generated elements on unmount.

### Canvas Output

The output provider creates and mounts one canvas element. `@nictus/core`
requires WebGPU, configures that canvas, and presents decoded frames through the
WebGPU pipeline. WebGPU initialization failure is reported as a session error.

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
- Settings come from the selected desktop capabilities or
  `AgentGame.capabilities`.
- The Console does not invent codecs, resolutions, frame rates, or statistics.
- An Agent node permits one running desktop or game card; the Broker enforces
  the same invariant independently of the UI.
- The application owns output DOM lifecycle; the SDK owns media binding.
- Input remains disabled until explicitly enabled by the user.
- Session creation failure removes generated output elements.
- Gateway RPC error wrappers are reduced to their human-readable message
  before the error page renders them.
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
- [Browser canvas output](../../core/receiver/render/controller.md)
- [Browser input](../../core/receiver/input/input.md)
