import type { StreamStats } from "../session/stats";

/**
 * Controls period and initial emission for one stats subscription.
 */
export interface StreamStatsSubscriptionOptions {
    /**
     * Requested sampling interval in milliseconds.
     *
     * Values below 100 are clamped to avoid excessive `getStats()` calls.
     */
    intervalMs?: number;
    /**
     * Whether to request one sample immediately after subscribing. Defaults to
     * `true`.
     */
    emitImmediately?: boolean;
}

/**
 * Shares one periodic stats request across multiple listeners.
 *
 * Multiple consumers can request different intervals. The sampler schedules at
 * the smallest active interval and emits each completed sample to every
 * listener.
 */
export class StatsSampler {
    private readonly listeners = new Map<(stats: StreamStats) => void, number>();
    private timer?: ReturnType<typeof setInterval>;
    private sampling = false;
    private stopped = false;

    public constructor(private readonly sample: () => Promise<StreamStats | undefined>) {}

    /**
     * Adds one listener and returns an idempotent unsubscribe callback.
     */
    public subscribe(
        listener: (stats: StreamStats) => void,
        options: StreamStatsSubscriptionOptions,
    ): () => void {
        if (this.stopped) {
            return () => {};
        }

        // Store per-listener intervals so one consumer can request faster stats
        // than another without creating a separate timer per listener.
        const intervalMs = Math.max(100, options.intervalMs ?? 1_000);
        this.listeners.set(listener, intervalMs);
        this.schedule();

        if (options.emitImmediately ?? true) {
            void this.sampleOnce();
        }

        let active = true;

        return () => {
            if (!active) {
                return;
            }

            active = false;
            this.listeners.delete(listener);
            this.schedule();
        };
    }

    /**
     * Stops the shared timer and prevents future listener calls.
     */
    public stop(): void {
        this.stopped = true;
        this.listeners.clear();

        if (this.timer !== undefined) {
            clearInterval(this.timer);
            this.timer = undefined;
        }
    }

    private schedule(): void {
        if (this.timer !== undefined) {
            clearInterval(this.timer);
            this.timer = undefined;
        }

        if (this.stopped || this.listeners.size === 0) {
            return;
        }

        // A single shared timer follows the fastest active subscriber.
        const intervalMs = Math.min(...this.listeners.values());
        this.timer = setInterval(() => {
            void this.sampleOnce();
        }, intervalMs);
    }

    private async sampleOnce(): Promise<void> {
        // Browser stats requests can overlap when a peer is transitioning.
        // Keep one request in flight and let the next timer tick try again.
        if (this.sampling || this.stopped) {
            return;
        }

        this.sampling = true;

        try {
            const stats = await this.sample();
            if (!stats || this.stopped) {
                return;
            }

            for (const listener of this.listeners.keys()) {
                listener(stats);
            }
        } catch {
            // Browser stats can fail transiently while a peer is transitioning.
        } finally {
            this.sampling = false;
        }
    }
}
