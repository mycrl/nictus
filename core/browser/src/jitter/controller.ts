import { resolveAdaptiveJitterBufferOptions } from "./options";
import { JitterBufferPolicy } from "./policy";
import type {
    AdaptiveJitterBufferOptions,
    JitterBufferStatsSample,
    LowLatencyReceiver,
    ResolvedAdaptiveJitterBufferOptions,
} from "./index";

/**
 * Owns adaptive jitter-buffer receivers and periodic sampling.
 *
 * Delay policy is delegated to {@link JitterBufferPolicy}; this controller
 * applies the policy to browser receivers.
 */
export class AdaptiveJitterBufferController {
    private readonly options?: ResolvedAdaptiveJitterBufferOptions;
    private readonly policy?: JitterBufferPolicy;
    private readonly receivers = new Set<LowLatencyReceiver>();
    private timer?: ReturnType<typeof setInterval>;
    private closed = false;

    public constructor(
        options: AdaptiveJitterBufferOptions | undefined,
        private readonly requestSample: () => Promise<unknown>,
    ) {
        this.options = resolveAdaptiveJitterBufferOptions(options);
        if (this.options) {
            this.policy = new JitterBufferPolicy(this.options);
        }
    }

    /**
     * Returns the current requested target, or `null` when disabled.
     */
    public get requestedTargetMs(): number | null {
        return this.policy?.target ?? null;
    }

    /**
     * Adds one receiver and starts periodic sampling after the first receiver.
     */
    public addReceiver(receiver: RTCRtpReceiver): void {
        if (!this.options || this.closed || !("jitterBufferTarget" in receiver)) {
            return;
        }

        const lowLatencyReceiver = receiver as LowLatencyReceiver;
        this.receivers.add(lowLatencyReceiver);
        this.applyTarget();

        // Older browsers expose playoutDelayHint instead of jitterBufferTarget.
        // Setting it to zero requests the lowest base delay; the policy adds
        // delay only when pressure is observed.
        if ("playoutDelayHint" in receiver) {
            try {
                receiver.playoutDelayHint = 0;
            } catch {
                // Deprecated browser shims may expose a throwing setter.
            }
        }

        this.start();
    }

    /**
     * Applies one cumulative sample to the policy and receiver set.
     */
    public observe(sample: JitterBufferStatsSample): void {
        if (!this.policy || this.closed) {
            return;
        }

        const targetMs = this.policy.observe(sample);
        this.applyTarget(targetMs);
    }

    /**
     * Stops sampling and releases receiver references.
     */
    public close(): void {
        this.closed = true;
        if (this.timer !== undefined) {
            clearInterval(this.timer);
            this.timer = undefined;
        }

        this.receivers.clear();
    }

    private start(): void {
        if (!this.options || this.closed || this.timer !== undefined || this.receivers.size === 0) {
            return;
        }

        // Sampling is intentionally asynchronous. A slow getStats call must not
        // block media processing or other stats subscribers.
        this.timer = setInterval(() => {
            void this.requestSample().catch(() => {});
        }, this.options.sampleIntervalMs);
    }

    private applyTarget(targetMs = this.policy?.target ?? 0): void {
        // Browser implementations may reject target updates during receiver
        // transitions. Treat that as transient and retry on the next sample.
        for (const receiver of this.receivers) {
            try {
                receiver.jitterBufferTarget = targetMs;
            } catch {
                // Feature detection can succeed while a browser rejects a value
                // during a transient receiver state.
            }
        }
    }
}
