# Console

> The Console is a browser application that discovers Agents through Gateway, opens SDK-managed sessions, supplies application-owned canvases, and presents real media and statistics.

## Read This When

Read this page before changing Console routes, stream URL parameters, Gateway reconnect behavior, output ownership, controls, or session UI.

## Responsibilities

- Display live Agent nodes and their configured monitor/game Sources.
- Respect the selected Source's capabilities, including its codec,
  resolution, frame rate, and bitrate choices.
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
- Agent Sources and capability lists returned by Gateway.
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

| Parameter | Values or meaning          |
| --------- | -------------------------- |
| `agent`   | Selected Agent ID          |
| `source`  | Selected Capture Source ID |
| `bitrate` | Selected target in kbps    |
| `codec`   | `avc`, `hevc`, or `av1`    |
| `width`   | Positive output width      |
| `height`  | Positive output height     |
| `fps`     | Positive frame rate        |

Example:

```text
/stream?agent=<id>&source=desktop&bitrate=4000&codec=avc&width=1920&height=1080&fps=60
/stream?agent=<id>&source=game-a&bitrate=8000&codec=av1&width=1920&height=1080&fps=60
```

The Agent page generates this URL from the selected codec, resolution, frame
rate, and target bitrate advertised by a Source.

The Console displays advertised bitrates and live video statistics in decimal
MB/s. The source capability, stream URL, and Gateway request retain their
existing kilobit-per-second values, so the display conversion is
`MB/s = bitrateKbps / 8000`.

The Stream page treats the selected bitrate as the target and derives the
encoder range before opening the session. The minimum is one third of the
target, clamped to 1–4 Mbps and capped by the target. The maximum is also the
target, so congestion control may adapt downward but never exceed the selected
quality budget. The resulting `minBitrateKbps`, `bitrateKbps`, and
`maxBitrateKbps` are sent unchanged through Gateway, Broker, and Agent to Core.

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

Local outbound WebSocket bytes are queued until the socket opens. The Broker
sends WebSocket Ping control frames for keepalive; browsers answer those frames
with Pong automatically, outside the Gateway binary stream.

### Agent Discovery

The Agents page fetches the Agent list on load and refreshes it every five
seconds. The subscription carries current state snapshots and later
`AgentEvent` changes. Each Agent node renders its `Source` cards; each Source
card selects a codec, resolution, frame rate, and target bitrate from the
values advertised for that Source.

Each `AgentEvent` carries `systemStatus` and the Broker-owned `statusCode` enum.
An Agent with `statusCode = occupied` displays an in-use badge and disables its
Source launch controls. The status code is advisory UI state: if two Consoles
race before either receives the event, the Broker still admits only one
`OpenSession` request and the other Console receives an error.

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
- Settings come from the selected `Source.capabilities`, including a bitrate
  listed by that profile.
- The Console does not invent codecs, resolutions, frame rates, or statistics.
- The Broker permits one active session per Agent independently of the UI.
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
- [Browser media output](../../core/receiver/render/output.md)
- [Browser input](../../core/receiver/input/input.md)
