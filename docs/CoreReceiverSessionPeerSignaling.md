# Browser Peer and Signaling

> `PeerConnectionController` owns the browser `RTCPeerConnection` and its media/data objects, while `SignalChannel` owns stream ordering and SDP/ICE exchange.

## Read This When

Read this page before changing RTC configuration, recv-only transceivers, input data-channel options, track handling, ICE candidate flow, or session negotiation.

## Responsibilities

### Peer Controller

- Create and configure `RTCPeerConnection`.
- Own the inbound `MediaStream`.
- Create the `input` data channel.
- Create recv-only video and optional audio transceivers before the first offer.
- Normalize connection, ICE, cursor, and input-channel state for SDK consumers.

### Signal Channel

- Generate local offers and answers.
- Apply remote descriptions.
- Forward local ICE candidates.
- Queue remote candidates until a remote description exists.
- Close both stream halves.

## Source Map

| Item              | Path                                     |
| ----------------- | ---------------------------------------- |
| Peer controller   | `core/receiver/src/rtc/peer.ts`          |
| Signaling channel | `core/receiver/src/rtc/signaling.ts`     |
| Session types     | `core/receiver/src/session/index.ts`     |
| RTC session wiring | `core/receiver/src/rtc/session.ts`      |

## Design

### Peer Configuration

The provider session always supplies ICE servers. Application `rtcConfiguration`
may add transport options, but `iceServers` are overwritten with provider values
and the ICE candidate pool size is forced to `0`.

The SDK sets:

```text
bundlePolicy       = max-bundle
iceCandidatePoolSize = 0
```

The browser receiver fixes the ICE candidate pool size to `0`. Applications
cannot enable pre-gathering before a peer connection has a local description,
which prevents stale pooled candidates from a previous closed session from
entering the next signaling generation.

### Recv-Only Transceivers

The peer adds a video transceiver with `recvonly` direction before negotiation. It adds an audio transceiver only when `audioEnabled` is true. This ensures the SDP advertises the expected inbound media sections.

### Input Data Channel

The browser creates:

```text
label        = input
ordered      = true
maxRetransmits = 0
binaryType   = arraybuffer
```

The channel is disposable and latency-sensitive. Ordered delivery keeps event order, but retransmission is disabled so stale pointer events cannot build a queue.

### Candidate Ordering

Remote ICE candidates may arrive before the answer or remote offer. `SignalChannel` stores them in `pendingCandidates` and applies them after the first remote description succeeds.

Local ICE candidates use the same ordering rule in the sending direction.
Candidates produced before the initial offer or answer is written are stored
separately and flushed only after that description has entered the signaling
stream. This prevents a pre-gathered ICE pool from placing candidates ahead of
the remote description required to consume them.

## Implementation

### Peer Events

| Event                            | Handling                                                                                               |
| -------------------------------- | ------------------------------------------------------------------------------------------------------ |
| `track`                          | Add deduplicated track to `MediaStream`, notify track listeners, and add receiver to jitter controller |
| `icecandidate`                   | Convert to transport-neutral `IceCandidate` and notify signaling listeners                             |
| `connectionstatechange`          | Notify state listeners                                                                                 |
| input channel open/closing/close | Notify readiness listeners                                                                             |
| input channel message            | Decode MessagePack host cursor state and notify only on change                                         |

Exceptions from one track listener or jitter tuning are contained so they cannot stop media delivery.

### Offerer Flow

`SignalChannel.startAsOfferer`:

1. Starts asynchronous remote signal consumption.
2. Creates the browser offer.
3. Applies it as the local description.
4. Emits and writes `Signal::Offer`.
5. Flushes any local ICE candidates produced while the description was being
   prepared, then forwards later candidates as they are produced.

### Remote Offer Flow

When a remote offer arrives:

1. Apply the remote description.
2. Mark remote description available.
3. Drain queued candidates.
4. Create an answer.
5. Apply the answer locally.
6. Emit and write the answer.

### Sending Input

`PeerConnectionController.sendInput` returns `false` unless the channel is open. It copies the caller's `Uint8Array` before calling `RTCDataChannel.send`, because input producers commonly reuse encoding buffers.

### Closing

`SignalChannel.close` is idempotent, stops candidate forwarding, and starts
cancelling both stream halves. Repeated calls share the same completion
promise.

`PeerConnectionController.close` removes listeners, closes the input channel
first, closes the peer, and clears all listener sets. `WebRtcSession` invokes it
immediately after starting signal-stream closure, without waiting for either
stream operation to settle.

## Collaborators

| Collaborator         | Interaction                                               |
| -------------------- | --------------------------------------------------------- |
| Application provider | Supplies remote signaling stream                          |
| `SignalChannel`      | Converts peer methods into ordered signaling behavior     |
| Renderer             | Receives tracks from `MediaStream` or track subscriptions |
| Input controller     | Uses input-channel state and send methods                 |
| Adaptive jitter      | Receives each RTP receiver                                |

## Invariants and Failure Handling

- ICE servers cannot be replaced by application RTC options.
- Input delivery is disposable and cannot grow a reliable retransmission backlog.
- Remote candidates are never applied before a remote description.
- Local candidates are never written before the initial offer or answer.
- Local candidates are ignored after signaling closes.
- Track duplication is prevented by track ID.
- Listener exceptions must not prevent delivery to other consumers.
- Signal stream completion without explicit close closes the session.
- A `failed` or `closed` peer is terminal for this session and starts local
  cleanup automatically. Transient `disconnected` states remain recoverable.

## Change Checklist

```powershell
yarn workspace @nictus/core typecheck
yarn build:console
```

WebRTC connectivity and browser/P2P behavior require user validation.

## Related Documents

- [WebRTC session](CoreReceiverSdkRtcSession.md)
- [Input transport](CoreReceiverInput.md)
- [Adaptive jitter](CoreReceiverJitter.md)
