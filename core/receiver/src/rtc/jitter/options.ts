import type {
    AdaptiveJitterBufferOptions,
    ResolvedAdaptiveJitterBufferOptions,
} from "./index";

/**
 * Validates option ranges and returns `undefined` when adaptation is disabled.
 */
export function resolveAdaptiveJitterBufferOptions(
    options: AdaptiveJitterBufferOptions | undefined,
): ResolvedAdaptiveJitterBufferOptions | undefined {
    if (!(options?.enabled ?? true)) {
        return undefined;
    }

    const minTargetMs = clampMilliseconds(options?.minTargetMs, 0, 0, 4000);
    const maxTargetMs = clampMilliseconds(options?.maxTargetMs, 80, minTargetMs, 4000);

    return {
        minTargetMs,
        maxTargetMs,
        stepMs: clampMilliseconds(options?.stepMs, 10, 1, 1000),
        sampleIntervalMs: clampMilliseconds(options?.sampleIntervalMs, 1000, 100, 10000),
        stableMs: clampMilliseconds(options?.stableMs, 5000, 1000, 60000),
    };
}

/**
 * Clamps a millisecond value into a safe finite range.
 */
export function clampMilliseconds(
    value: number | undefined,
    fallback: number,
    minimum: number,
    maximum: number,
): number {
    const resolved = Number.isFinite(value) ? (value as number) : fallback;

    return Math.min(maximum, Math.max(minimum, resolved));
}
