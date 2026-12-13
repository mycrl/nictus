# Browser Statistics

> `StreamStatsReader` reduces browser RTC reports into stable SDK metrics and `StatsSampler` shares one periodic sampling loop across multiple application listeners.

## Read This When

Read this page before changing RTT selection, bitrate/FPS derivation, latency definition, jitter metrics, packet loss, or subscription timing.

## Responsibilities

- Select the relevant inbound video and ICE transport sections.
- Derive interval and rolling-window rates from cumulative counters.
- Normalize seconds/milliseconds and bytes/bits.
- Feed cumulative samples into adaptive jitter.
- Share periodic `getStats()` calls across listeners.

## Source Map

| Item                      | Path                                    |
| ------------------------- | --------------------------------------- |
| Stats model and reader    | `core/receiver/src/session/stats.ts`    |
| Subscription sampler      | `core/receiver/src/connection/stats.ts` |
| Media facade subscription | `core/receiver/src/media/session.ts`    |
| Jitter observer           | `core/receiver/src/jitter/`             |

## Design

### Public Model

`StreamStats` contains:

```text
latencyMs
roundTripMs
bitrateKbps (one-second rolling video payload average)
framesPerSecond
jitterMs
packetLossPercent
framesDecoded
framesDropped
freezeCount
jitterBufferMs
jitterBufferMinimumMs
jitterBufferTargetMs
decodeMs
```

All values are real RTC-derived data or normalized calculations from them.

### Candidate Selection

RTT selection prefers:

1. The candidate pair explicitly selected by the transport.
2. A succeeded and selected pair with RTT.
3. A succeeded and nominated pair with RTT.
4. Any succeeded pair with RTT, preferring higher received bytes.
5. Any pair with RTT.

Current RTT uses milliseconds directly. If absent, average RTT is derived from total RTT and response count.

### Derived Rates

The reader stores a bounded history of video payload byte and decoded-frame
samples. Both rates are calculated over the same one-second window.

- Video payload bytes remove the RTX retransmission subset from
  cumulative `bytesReceived` before calculating the interval rate.
- Bitrate uses the video payload bytes delta between the oldest retained sample
  and the current sample over elapsed milliseconds.
- FPS uses the decoded-frame delta over the same elapsed interval.
- The first sample reports zero for both rates.

## Implementation

### Reading

The reader iterates the `RTCStatsReport` once and extracts:

- Inbound video RTP stats.
- Transport stats.
- Candidate-pair stats.

It then calculates:

```text
latencyMs = roundTripMs / 2 + jitterBufferMs
videoPayloadBytesReceived = max(0, bytesReceived - retransmittedBytesReceived)
packetLossPercent = packetsLost / (packetsLost + packetsReceived) * 100
jitterBufferMs = jitterBufferDelay / emittedCount * 1000
jitterBufferMinimumMs = minimumDelay / emittedCount * 1000
decodeMs = totalDecodeTime / framesDecoded * 1000
```

When both RTT and jitter-buffer delay are zero, latency is reported as zero.
`bitrateKbps` therefore describes received video payload rather than transport
retransmission throughput. Bitrate and FPS use the same one-second rolling
window, so their displayed values describe the same reporting period.

### Shared Reader

`StreamStatsReader.get()` stores one in-flight promise. Concurrent application and jitter requests share that browser call. The promise is cleared after completion, whether success or failure.

### Jitter Feed

The same cumulative sample is passed to the adaptive policy:

```text
timestampMs
framesReceived
framesDropped
freezeCount
jitterBufferDelay
jitterBufferEmittedCount
jitterBufferMinimumDelay
```

### Subscription Sampling

`StatsSampler` supports per-listener intervals with one shared timer:

- Minimum interval is clamped to 100 ms.
- Default interval is 1000 ms.
- The timer uses the smallest active interval.
- Every completed sample is emitted to all listeners.
- `emitImmediately` defaults to true.
- Only one sample request can be in flight.
- Transient errors are ignored until a later tick.

## Collaborators

| Collaborator                     | Interaction                             |
| -------------------------------- | --------------------------------------- |
| `PeerConnectionController`       | Provides `RTCPeerConnection.getStats()` |
| `AdaptiveJitterBufferController` | Observes cumulative samples             |
| Console UI                       | Displays current normalized metrics     |
| `MediaSessionMedia`              | Exposes subscription API                |

## Invariants and Failure Handling

- Counters are cumulative in RTC; interval values require deltas.
- A bytes or decoded-frame counter rollback resets rate history and reports zero
  for both rates in that sample.
- Missing optional fields become zero or a documented fallback.
- Stats errors do not close the session.
- Sampling is asynchronous and cannot block frame presentation.
- Listener intervals do not create one browser polling loop per listener.
- Jitter target is `null` when adaptation is disabled.

## Change Checklist

```powershell
yarn workspace @nictus/core typecheck
yarn build:console
```

Compare displayed metrics against browser devtools or RTC internals when changing formulas.

## Related Documents

- [Adaptive jitter](../jitter/jitter.md)
- [Session backend](../sdk/session-backend.md)
- [Console integration](../../../integration/apps/console.md)
