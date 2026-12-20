import type { JitterBufferStatsSample } from "../jitter/index";

/**
 * Inbound video and network metrics for one streaming session.
 */
export interface StreamStats {
    /**
     * Estimated network plus browser-buffer latency.
     */
    latencyMs: number;
    /**
     * Current selected ICE candidate-pair round-trip time.
     */
    roundTripMs: number;
    /**
     * Recent inbound video payload bitrate in kilobits per second.
     *
     * RTX retransmissions are excluded so packet loss does not inflate the
     * displayed video bitrate. The value is measured over a one-second rolling
     * window so it has the same comparison interval as the reported frame rate.
     */
    bitrateKbps: number;
    /**
     * Decoded frame rate measured over the same one-second window as bitrate.
     */
    framesPerSecond: number;
    /**
     * RTP jitter in milliseconds.
     */
    jitterMs: number;
    /**
     * Packet-loss percentage across the inbound video stream.
     */
    packetLossPercent: number;
    /**
     * Cumulative decoded frames.
     */
    framesDecoded: number;
    /**
     * Cumulative frames dropped before decoding.
     */
    framesDropped: number;
    /**
     * Cumulative decoder freeze events.
     */
    freezeCount: number;
    /**
     * Average delay spent in the browser jitter buffer.
     */
    jitterBufferMs: number;
    /**
     * Network-driven minimum jitter-buffer delay.
     */
    jitterBufferMinimumMs: number;
    /**
     * Current requested jitter-buffer target, or `null` when disabled.
     */
    jitterBufferTargetMs: number | null;
    /**
     * Average video decode time per decoded frame.
     */
    decodeMs: number;
}

type VideoInboundStats = RTCInboundRtpStreamStats & {
    framesDecoded?: number;
    framesDropped?: number;
    framesReceived?: number;
    freezeCount?: number;
    jitterBufferDelay?: number;
    jitterBufferEmittedCount?: number;
    jitterBufferMinimumDelay?: number;
    retransmittedBytesReceived?: number;
    totalDecodeTime?: number;
};

type IceCandidatePairStats = RTCIceCandidatePairStats & {
    currentRoundTripTime?: number;
    nominated?: boolean;
    selected?: boolean;
    totalRoundTripTime?: number;
    responsesReceived?: number;
};

type TransportStats = RTCTransportStats & {
    selectedCandidatePairId?: string;
};

interface StatsSource {
    getStats(): Promise<RTCStatsReport>;
}

interface JitterBufferObserver {
    readonly requestedTargetMs: number | null;
    observe(sample: JitterBufferStatsSample): void;
}

interface VideoRateSample {
    timestampMs: number;
    bytesReceived: number;
    framesDecoded: number;
}

interface VideoRates {
    bitrateKbps: number;
    framesPerSecond: number;
}

/**
 * Calculates one-second video and bitrate rates from cumulative counters.
 *
 * The window is based on monotonic timestamps rather than the number of calls,
 * so Console and jitter-buffer sampling cannot shorten the reporting interval
 * when their timers are offset. The oldest sample is pruned as time advances.
 */
class VideoRateWindow {
    private static readonly windowMs = 1_000;
    private readonly samples: VideoRateSample[] = [];

    public sample(
        timestampMs: number,
        bytesReceived: number,
        framesDecoded: number,
    ): VideoRates {
        this.samples.push({
            timestampMs,
            bytesReceived,
            framesDecoded,
        });

        const cutoffMs = timestampMs - VideoRateWindow.windowMs;

        // Keep one sample at or before the cutoff so the elapsed interval is
        // close to the requested window even when the timer runs late.
        while (this.samples.length > 2 && this.samples[1].timestampMs <= cutoffMs) {
            this.samples.shift();
        }

        const oldest = this.samples[0];
        if (
            bytesReceived < oldest.bytesReceived ||
            framesDecoded < oldest.framesDecoded
        ) {
            this.samples.splice(0, this.samples.length - 1);

            return {
                bitrateKbps: 0,
                framesPerSecond: 0,
            };
        }

        const elapsedMs = timestampMs - oldest.timestampMs;
        if (elapsedMs <= 0) {
            return {
                bitrateKbps: 0,
                framesPerSecond: 0,
            };
        }

        const bytes = Math.max(0, bytesReceived - oldest.bytesReceived);
        const frames = Math.max(0, framesDecoded - oldest.framesDecoded);

        return {
            bitrateKbps: (bytes * 8) / elapsedMs,
            framesPerSecond: (frames * 1000) / elapsedMs,
        };
    }
}

/**
 * Reads cumulative RTC stats and normalizes them for SDK consumers.
 *
 * The reader owns one-second rate history and coalesces concurrent requests so
 * stats subscriptions and jitter-buffer adaptation share one browser call.
 */
export class StreamStatsReader {
    private readonly videoRates = new VideoRateWindow();
    private currentRequest?: Promise<StreamStats>;

    public constructor(
        private readonly statsSource: StatsSource,
        private readonly jitterBuffer: JitterBufferObserver,
    ) {}

    /**
     * Returns the current normalized sample.
     */
    public get(): Promise<StreamStats> {
        if (!this.currentRequest) {
            this.currentRequest = this.read().finally(() => {
                this.currentRequest = undefined;
            });
        }

        return this.currentRequest;
    }

    private async read(): Promise<StreamStats> {
        const report = await this.statsSource.getStats();
        let video: VideoInboundStats | undefined;
        let transport: TransportStats | undefined;
        const candidatePairs: IceCandidatePairStats[] = [];

        // Reduce the larger browser report to the three sections needed by the
        // public stats model.
        for (const stats of report.values()) {
            if (stats.type === "inbound-rtp" && stats.kind === "video") {
                video = stats as VideoInboundStats;
            } else if (stats.type === "transport") {
                transport = stats as TransportStats;
            } else if (stats.type === "candidate-pair") {
                candidatePairs.push(stats as IceCandidatePairStats);
            }
        }

        // RTT can be exposed either by the selected transport or by an
        // individual succeeded candidate pair depending on browser version.
        const candidatePair = selectCandidatePair(report, transport, candidatePairs);
        const timestampMs = performance.now();
        const bytesReceived = video?.bytesReceived ?? 0;
        const retransmittedBytesReceived = video?.retransmittedBytesReceived ?? 0;
        const videoPayloadBytesReceived = Math.max(
            0,
            bytesReceived - retransmittedBytesReceived,
        );
        const framesDecoded = video?.framesDecoded ?? video?.framesReceived ?? 0;
        const framesDropped = video?.framesDropped ?? 0;
        const framesReceived = video?.framesReceived ?? 0;
        const freezeCount = video?.freezeCount ?? 0;
        const jitterBufferDelay = video?.jitterBufferDelay ?? 0;
        const jitterBufferEmittedCount = video?.jitterBufferEmittedCount ?? 0;
        const jitterBufferMinimumDelay = video?.jitterBufferMinimumDelay ?? 0;
        const rates = this.videoRates.sample(
            timestampMs,
            videoPayloadBytesReceived,
            framesDecoded,
        );
        const packetsLost = video?.packetsLost ?? 0;
        const packetsReceived = video?.packetsReceived ?? 0;
        const packetsTotal = packetsLost + packetsReceived;
        const roundTripMs = candidateRoundTripTime(candidatePair) ?? 0;
        const jitterBufferMs =
            jitterBufferEmittedCount > 0
                ? (jitterBufferDelay / jitterBufferEmittedCount) * 1000
                : 0;
        const jitterBufferMinimumMs =
            jitterBufferEmittedCount > 0
                ? (jitterBufferMinimumDelay / jitterBufferEmittedCount) * 1000
                : 0;
        const decodeMs =
            framesDecoded > 0 ? ((video?.totalDecodeTime ?? 0) / framesDecoded) * 1000 : 0;

        // Feed the same normalized sample to the adaptive jitter policy.
        if (video) {
            this.jitterBuffer.observe({
                timestampMs,
                framesReceived,
                framesDropped,
                freezeCount,
                jitterBufferDelay,
                jitterBufferEmittedCount,
                jitterBufferMinimumDelay,
            });
        }

        return {
            latencyMs: roundTripMs > 0 || jitterBufferMs > 0 ? roundTripMs / 2 + jitterBufferMs : 0,
            roundTripMs,
            bitrateKbps: rates.bitrateKbps,
            framesPerSecond: rates.framesPerSecond,
            jitterMs: (video?.jitter ?? 0) * 1000,
            packetLossPercent: packetsTotal > 0 ? (packetsLost / packetsTotal) * 100 : 0,
            framesDecoded,
            framesDropped,
            freezeCount,
            jitterBufferMs,
            jitterBufferMinimumMs,
            jitterBufferTargetMs: this.jitterBuffer.requestedTargetMs,
            decodeMs,
        };
    }
}

function selectCandidatePair(
    report: RTCStatsReport,
    transport: TransportStats | undefined,
    pairs: IceCandidatePairStats[],
): IceCandidatePairStats | undefined {
    // Prefer the transport-selected pair, then fall back through progressively
    // weaker heuristics for older browsers and transient stats states.
    const selectedId = transport?.selectedCandidatePairId;
    const transportPair = selectedId
        ? (report.get(selectedId) as IceCandidatePairStats | undefined)
        : undefined;
    if ((candidateRoundTripTime(transportPair) ?? 0) > 0) {
        return transportPair;
    }

    return (
        pairs.find(
            (pair) =>
                pair.selected &&
                pair.state === "succeeded" &&
                (candidateRoundTripTime(pair) ?? 0) > 0,
        ) ??
        pairs.find(
            (pair) =>
                pair.nominated &&
                pair.state === "succeeded" &&
                (candidateRoundTripTime(pair) ?? 0) > 0,
        ) ??
        pairs
            .filter((pair) => pair.state === "succeeded" && (candidateRoundTripTime(pair) ?? 0) > 0)
            .sort((left, right) => (right.bytesReceived ?? 0) - (left.bytesReceived ?? 0))[0] ??
        pairs.find((pair) => (candidateRoundTripTime(pair) ?? 0) > 0)
    );
}

function candidateRoundTripTime(candidatePair?: IceCandidatePairStats): number | undefined {
    if (!candidatePair) {
        return undefined;
    }

    const currentRoundTripTime = candidatePair.currentRoundTripTime;
    if (currentRoundTripTime !== undefined && currentRoundTripTime > 0) {
        return currentRoundTripTime * 1000;
    }

    const responsesReceived = candidatePair.responsesReceived;
    if (responsesReceived !== undefined && responsesReceived > 0) {
        return ((candidatePair.totalRoundTripTime ?? 0) / responsesReceived) * 1000;
    }

    return undefined;
}
