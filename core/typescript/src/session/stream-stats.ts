import type { JitterBufferStatsSample } from "../adaptive-jitter-buffer/index.js";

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
     * Recent inbound video bitrate in kilobits per second.
     */
    bitrateKbps: number;
    /**
     * Current decoded frame rate.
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
    framesPerSecond?: number;
    framesReceived?: number;
    freezeCount?: number;
    jitterBufferDelay?: number;
    jitterBufferEmittedCount?: number;
    jitterBufferMinimumDelay?: number;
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

interface PreviousVideoStats {
    bytesReceived: number;
    framesDecoded: number;
    timestampMs: number;
}

/**
 * Reads cumulative RTC stats and normalizes them for SDK consumers.
 *
 * The reader owns the previous sample needed for bitrate and frame-rate deltas,
 * and coalesces concurrent requests so stats subscriptions and jitter-buffer
 * adaptation share one browser call.
 */
export class StreamStatsReader {
    private previousVideoStats?: PreviousVideoStats;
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
        report.forEach((stats) => {
            if (stats.type === "inbound-rtp" && stats.kind === "video") {
                video = stats as VideoInboundStats;
            } else if (stats.type === "transport") {
                transport = stats as TransportStats;
            } else if (stats.type === "candidate-pair") {
                candidatePairs.push(stats as IceCandidatePairStats);
            }
        });

        // RTT can be exposed either by the selected transport or by an
        // individual succeeded candidate pair depending on browser version.
        const candidatePair = selectCandidatePair(report, transport, candidatePairs);
        const timestampMs = performance.now();
        const bytesReceived = video?.bytesReceived ?? 0;
        const framesDecoded = video?.framesDecoded ?? video?.framesReceived ?? 0;
        const framesDropped = video?.framesDropped ?? 0;
        const framesReceived = video?.framesReceived ?? 0;
        const freezeCount = video?.freezeCount ?? 0;
        const jitterBufferDelay = video?.jitterBufferDelay ?? 0;
        const jitterBufferEmittedCount = video?.jitterBufferEmittedCount ?? 0;
        const jitterBufferMinimumDelay = video?.jitterBufferMinimumDelay ?? 0;
        // Bitrate and frame rate are derived from consecutive cumulative
        // samples; the first call therefore reports zero-rate fields.
        const previous = this.previousVideoStats;
        const elapsedMs = previous ? timestampMs - previous.timestampMs : 0;
        const bitrateKbps =
            previous && elapsedMs > 0
                ? ((bytesReceived - previous.bytesReceived) * 8) / elapsedMs
                : 0;
        const measuredFps =
            previous && elapsedMs > 0
                ? ((framesDecoded - previous.framesDecoded) * 1000) / elapsedMs
                : 0;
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

        this.previousVideoStats = {
            bytesReceived,
            framesDecoded,
            timestampMs,
        };

        return {
            latencyMs:
                roundTripMs > 0 || jitterBufferMs > 0 ? roundTripMs / 2 + jitterBufferMs : 0,
            roundTripMs,
            bitrateKbps,
            framesPerSecond: video?.framesPerSecond ?? measuredFps,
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

    if ((candidatePair.currentRoundTripTime ?? 0) > 0) {
        return candidatePair.currentRoundTripTime! * 1000;
    }

    if ((candidatePair.responsesReceived ?? 0) > 0) {
        return ((candidatePair.totalRoundTripTime ?? 0) / candidatePair.responsesReceived!) * 1000;
    }

    return undefined;
}
