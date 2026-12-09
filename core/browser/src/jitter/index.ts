/**
 * Public adaptive jitter-buffer entry point.
 *
 * Exposes configuration, stats samples, and the controller while keeping the
 * pure policy and option-resolution implementation private to the package.
 */
export { AdaptiveJitterBufferController } from "./controller.js";

/**
 * Configuration for adaptive browser jitter-buffer targets.
 *
 * The controller starts at the minimum target and increases it only after
 * observed decode drops, freezes, or sustained network-buffer pressure.
 */
export interface AdaptiveJitterBufferOptions {
    /**
     * Whether adaptation is enabled.
     *
     * Defaults to `true`, starting at `minTargetMs` and adjusting only when
     * observed buffering pressure changes.
     */
    enabled?: boolean;
    /**
     * Lowest jitter-buffer target in milliseconds.
     */
    minTargetMs?: number;
    /**
     * Highest jitter-buffer target in milliseconds.
     */
    maxTargetMs?: number;
    /**
     * Amount added or removed per policy adjustment.
     */
    stepMs?: number;
    /**
     * Interval between statistics requests.
     */
    sampleIntervalMs?: number;
    /**
     * Stable time required before reducing the target.
     */
    stableMs?: number;
}

/**
 * Cumulative RTC stats required by the adaptive policy.
 */
export interface JitterBufferStatsSample {
    /**
     * Monotonic client timestamp in milliseconds.
     */
    timestampMs: number;
    /**
     * Cumulative received video frames.
     */
    framesReceived: number;
    /**
     * Cumulative frames dropped before decoding.
     */
    framesDropped: number;
    /**
     * Cumulative freeze events.
     */
    freezeCount: number;
    /**
     * Cumulative seconds spent in the jitter buffer.
     */
    jitterBufferDelay: number;
    /**
     * Cumulative frames emitted from the jitter buffer.
     */
    jitterBufferEmittedCount: number;
    /**
     * Cumulative network-driven minimum delay in seconds.
     */
    jitterBufferMinimumDelay: number;
}

/**
 * Sanitized options consumed by the policy and controller.
 */
export interface ResolvedAdaptiveJitterBufferOptions {
    minTargetMs: number;
    maxTargetMs: number;
    stepMs: number;
    sampleIntervalMs: number;
    stableMs: number;
}

/**
 * Browser receiver with optional low-latency jitter-buffer properties.
 */
export type LowLatencyReceiver = RTCRtpReceiver & {
    jitterBufferTarget?: number;
    playoutDelayHint?: number;
};
