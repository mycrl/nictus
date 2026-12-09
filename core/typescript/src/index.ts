/**
 * Public browser SDK entry point.
 *
 * Gateway discovery types come from `@nictus/gateway`. Streaming, input, and
 * adaptive jitter-buffer APIs are exposed through this package and its
 * `@nictus/core/session` and `@nictus/core/input` subpaths.
 */
export { Gateway } from "@nictus/gateway";
export type {
    GatewayObserver,
    IceCandidate,
    IceServer,
    Node,
    NodeEvent,
    SdpDescription,
    Session,
    SessionConnection,
    SessionInfo,
    SessionParams,
    Signal,
    VideoCapabilities,
    VideoCodec,
    VideoResolution,
    VideoSettings,
} from "@nictus/gateway";

export type {
    StreamStats,
    StreamingRtcConfiguration,
} from "./session/index.js";
export type { AdaptiveJitterBufferOptions } from "./adaptive-jitter-buffer/index.js";
export type { StreamStatsSubscriptionOptions } from "./stats-sampler.js";
export type { StreamingConnection } from "./streaming-connection.js";
export type {
    StreamCodec,
    StreamingConnectionOptions,
    StreamingInputOptions,
    StreamRequest,
    StreamResolution,
    StreamVideoSettings,
} from "./stream-types.js";
export { StreamingService } from "./streaming-service.js";
