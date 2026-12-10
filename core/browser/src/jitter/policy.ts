import type { JitterBufferStatsSample, ResolvedAdaptiveJitterBufferOptions } from "./index";

type PreviousStats = Omit<JitterBufferStatsSample, "timestampMs">;

/**
 * Pure target-delay policy derived from consecutive cumulative stats samples.
 *
 * This class owns no timers, browser objects, or DOM APIs. It can be tested by
 * feeding timestamped samples directly.
 */
export class JitterBufferPolicy {
    private previousStats?: PreviousStats;
    private targetMs: number;
    private stableSinceMs = 0;
    private pressureSamples = 0;

    public constructor(private readonly options: ResolvedAdaptiveJitterBufferOptions) {
        this.targetMs = options.minTargetMs;
    }

    /**
     * Returns the current target delay in milliseconds.
     */
    public get target(): number {
        return this.targetMs;
    }

    /**
     * Applies one sample and returns the resulting target delay.
     */
    public observe(sample: JitterBufferStatsSample): number {
        const previous = this.previousStats;
        this.previousStats = {
            framesReceived: sample.framesReceived,
            framesDropped: sample.framesDropped,
            freezeCount: sample.freezeCount,
            jitterBufferDelay: sample.jitterBufferDelay,
            jitterBufferEmittedCount: sample.jitterBufferEmittedCount,
            jitterBufferMinimumDelay: sample.jitterBufferMinimumDelay,
        };

        // The policy needs deltas, so the first sample establishes a baseline.
        if (!previous) {
            return this.targetMs;
        }

        const receivedDelta = Math.max(0, sample.framesReceived - previous.framesReceived);
        const droppedDelta = Math.max(0, sample.framesDropped - previous.framesDropped);
        const freezeDelta = Math.max(0, sample.freezeCount - previous.freezeCount);
        const emittedDelta = Math.max(
            0,
            sample.jitterBufferEmittedCount - previous.jitterBufferEmittedCount,
        );

        const minimumDelayDelta = Math.max(
            0,
            sample.jitterBufferMinimumDelay - previous.jitterBufferMinimumDelay,
        );

        const minimumDelayMs = emittedDelta > 0 ? (minimumDelayDelta / emittedDelta) * 1000 : 0;

        // Decoder drops and freezes are immediate pressure signals. Increase the
        // target at once so replay can smooth the next frames.
        if (receivedDelta > 0 && (droppedDelta > 0 || freezeDelta > 0)) {
            this.pressureSamples = 0;
            this.targetMs = Math.min(this.options.maxTargetMs, this.targetMs + this.options.stepMs);
            this.stableSinceMs = sample.timestampMs;

            return this.targetMs;
        }

        // Network-driven minimum delay is noisier. Require two consecutive
        // samples before increasing latency.
        if (receivedDelta > 0 && minimumDelayMs > this.targetMs + this.options.stepMs / 2) {
            this.pressureSamples += 1;
            if (this.pressureSamples >= 2) {
                this.pressureSamples = 0;
                this.targetMs = Math.min(
                    this.options.maxTargetMs,
                    this.targetMs + this.options.stepMs,
                );

                this.stableSinceMs = sample.timestampMs;

                return this.targetMs;
            }
        } else {
            this.pressureSamples = 0;
        }

        if (this.stableSinceMs === 0) {
            this.stableSinceMs = sample.timestampMs;
        }

        // Reduce only after a stable period and only when the network-reported
        // minimum delay no longer requires the current target.
        const canReduce =
            minimumDelayMs <= this.targetMs + this.options.stepMs / 2 || minimumDelayMs === 0;

        if (
            canReduce &&
            this.targetMs > this.options.minTargetMs &&
            sample.timestampMs - this.stableSinceMs >= this.options.stableMs
        ) {
            this.targetMs = Math.max(this.options.minTargetMs, this.targetMs - this.options.stepMs);
            this.stableSinceMs = sample.timestampMs;
        }

        return this.targetMs;
    }
}
