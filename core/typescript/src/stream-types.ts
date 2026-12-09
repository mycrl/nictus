import type { AdaptiveJitterBufferOptions } from "./adaptive-jitter-buffer/index.js";
import type { InputControllerOptions } from "./input/index.js";
import type { StreamingRtcConfiguration } from "./session/index.js";
import type { StreamStatsSubscriptionOptions } from "./stats-sampler.js";

/**
 * Video codec requested from a streaming node.
 */
export type StreamCodec = "h264" | "hevc" | "av1";

/**
 * Encoded video dimensions requested for a streaming connection.
 */
export interface StreamResolution {
    /**
     * Visible width in pixels.
     */
    width: number;
    /**
     * Visible height in pixels.
     */
    height: number;
}

/**
 * Video quality requested when opening a streaming connection.
 */
export interface StreamVideoSettings {
    /**
     * Codec used by the node encoder.
     */
    codec: StreamCodec;
    /**
     * Requested encoded resolution.
     */
    resolution: StreamResolution;
    /**
     * Maximum frame rate requested from the node.
     */
    frameRate: number;
    /**
     * Maximum outbound target bitrate in kilobits per second.
     */
    bitrateKbps: number;
}

/**
 * Parameters used to open one media connection to a node.
 */
export interface StreamRequest {
    /**
     * Node that will host the session.
     */
    nodeId: string;
    /**
     * Video quality requested for the node encoder.
     */
    video: StreamVideoSettings;
}

/**
 * Browser input behavior applied when an input element is attached.
 *
 * The element and send callback are supplied by the connection itself.
 */
export type StreamingInputOptions = Omit<InputControllerOptions, "element" | "send">;

/**
 * Optional behavior for one high-level streaming connection.
 */
export interface StreamingConnectionOptions {
    /**
     * Additional peer-connection options. ICE servers always come from the
     * gateway session.
     */
    rtcConfiguration?: StreamingRtcConfiguration;
    /**
     * Adaptive inbound jitter-buffer behavior.
     */
    adaptiveJitterBuffer?: AdaptiveJitterBufferOptions;
    /**
     * Keyboard and pointer behavior used when input capture is active.
     */
    input?: StreamingInputOptions;
}

export type { StreamStatsSubscriptionOptions };
