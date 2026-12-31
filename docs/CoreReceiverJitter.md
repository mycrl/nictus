# Adaptive Jitter Buffer

> The adaptive jitter controller starts at the minimum target, increases delay on decode or network pressure, and reduces it only after a sustained stable period.

## Read This When

Read this page before changing default targets, policy thresholds, receiver compatibility, stats integration, timers, or browser fallbacks.

## Responsibilities

`AdaptiveJitterBufferController`:

- Tracks inbound RTP receivers.
- Applies one shared target delay.
- Samples statistics periodically after the first receiver.
- Supports modern `jitterBufferTarget` and older `playoutDelayHint`.

`JitterBufferPolicy`:

- Converts consecutive cumulative stats samples into deltas.
- Decides when to increase, hold, or reduce the target.

## Source Map

| Item                     | Path                                         |
| ------------------------ | -------------------------------------------- |
| Public options and types | `core/receiver/src/rtc/jitter/index.ts`      |
| Option validation        | `core/receiver/src/rtc/jitter/options.ts`    |
| Pure policy              | `core/receiver/src/rtc/jitter/policy.ts`     |
| Browser controller       | `core/receiver/src/rtc/jitter/controller.ts` |
| Stats reader             | `core/receiver/src/rtc/stats.ts`             |

## Design

### Defaults

```text
enabled          true
minTargetMs      0
maxTargetMs      80
stepMs           10
sampleIntervalMs 1000
stableMs         5000
```

Validation clamps values:

- Targets to `0..=4000`.
- Maximum target to at least the minimum target.
- Step to `1..=1000`.
- Sample interval to `100..=10000`.
- Stable duration to `1000..=60000`.

### Pressure Signals

The policy uses deltas from cumulative samples:

- Received frames.
- Frames dropped before decode.
- Freeze count.
- Jitter-buffer emitted count.
- Network minimum delay.

A received interval with any decode drop or freeze increases the target by one step immediately. Network minimum delay is noisier, so it must exceed the current target plus half a step for two consecutive samples before increasing.

### Conservative Reduction

The target decreases by one step only when:

- It is above the minimum.
- Network minimum delay no longer requires the current target.
- The stable duration has elapsed since the last adjustment.

## Implementation

### Receiver Integration

`addReceiver` ignores:

- Disabled adaptation.
- Closed controllers.
- Receivers without `jitterBufferTarget`.

For compatible receivers it:

1. Stores the receiver.
2. Applies the current target.
3. Sets `playoutDelayHint = 0` when the deprecated property exists.
4. Starts periodic sampling.

Target assignment errors are treated as transient during receiver transitions and retried on the next sample.

### Sampling

`WebRtcSession` constructs the jitter controller with a function that calls the
shared `StreamStatsReader`. After the first receiver, `setInterval` requests
samples at the configured interval.

The stats reader also feeds each application-triggered sample into the same policy, so all stats consumers remain consistent.

### Initial Baseline

The first cumulative sample establishes a baseline and does not change the target. Rates and pressure require a second sample.

### Statistics Exposure

`requestedTargetMs` is returned by the stats reader as `jitterBufferTargetMs`. It is `null` when adaptation is disabled.

### Cleanup

`close()` clears the timer and receiver set. No receiver is mutated after close.

## Collaborators

| Collaborator               | Interaction                                              |
| -------------------------- | -------------------------------------------------------- |
| `PeerConnectionController` | Calls `addReceiver` for each RTP track receiver          |
| `StreamStatsReader`        | Supplies cumulative stats and exposes current target     |
| Console UI                 | Displays current target and measured jitter-buffer delay |
| Browser RTC implementation | Applies `jitterBufferTarget`                             |

## Invariants and Failure Handling

- The initial target is the minimum.
- Increases can happen quickly; decreases require sustained stability.
- One controller uses one sample timer for all receivers.
- Sampling is asynchronous and never blocks frame processing.
- Unsupported receivers are ignored rather than failing the session.
- Transient browser setter failures are retried.
- `close()` is safe to call repeatedly.

## Change Checklist

```powershell
yarn workspace @nictus/core typecheck
yarn build:console
```

Validate policy changes against real RTC stats and playback behavior; do not infer network quality from UI state.

## Related Documents

- [Statistics](CoreReceiverSessionStats.md)
- [Peer and signaling](CoreReceiverSessionPeerSignaling.md)
- [WebRTC session](CoreReceiverSdkRtcSession.md)
