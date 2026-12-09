import type { MouseMode } from "./input/index.js";
import type { StreamStats } from "./session/index.js";
import type { StreamStatsSubscriptionOptions } from "./stats-sampler.js";
import type {
    StreamingConnectionOptions,
    StreamingInputOptions,
    StreamVideoSettings,
} from "./stream-types.js";

/**
 * One active media connection to a remote node.
 *
 * The connection owns WebRTC signaling, the peer connection, MediaStream,
 * input data channel, and statistics sampling. The embedding application keeps
 * ownership of the gateway connection, video rendering, and UI state.
 *
 * Events:
 * - `connectionstatechange` carries `RTCPeerConnectionState` in `detail`.
 * - `controlchange` carries the enabled state in `detail`.
 * - `mousemodechange` carries {@link MouseMode} in `detail`.
 * - `close` is emitted exactly once after all resources are released.
 */
export interface StreamingConnection extends EventTarget {
    /**
     * Server-assigned session identifier.
     */
    readonly id: string;
    /**
     * Node hosting the session.
     */
    readonly nodeId: string;
    /**
     * Video settings selected when the connection was opened.
     */
    readonly settings: StreamVideoSettings;
    /**
     * Inbound audio and video. Tracks may be added after opening.
     */
    readonly mediaStream: MediaStream;
    /**
     * Current aggregate peer-connection state.
     */
    readonly connectionState: RTCPeerConnectionState;
    /**
     * Whether the connection has completed shutdown.
     */
    readonly isClosed: boolean;

    /**
     * Attaches the element that receives keyboard and pointer input.
     *
     * Input collection starts only after `setControlEnabled(true)`.
     * Calling this again detaches the previous element without affecting media.
     */
    attachInput(element: HTMLElement, options?: StreamingInputOptions): void;

    /**
     * Detaches and stops input collection without closing media.
     */
    detachInput(): void;

    /**
     * Enables or disables browser-to-node input collection.
     */
    setControlEnabled(enabled: boolean): void;

    /**
     * Selects absolute desktop or relative pointer movement.
     */
    setMouseMode(mode: MouseMode): void;

    /**
     * Subscribes to periodically sampled stream statistics.
     *
     * All active subscriptions share one sampler. Sampling starts immediately
     * when requested and stops when the last subscription is removed or the
     * connection closes. The returned unsubscribe function is idempotent.
     */
    subscribeStats(
        listener: (stats: StreamStats) => void,
        options?: StreamStatsSubscriptionOptions,
    ): () => void;

    /**
     * Closes input, signaling, peer media, and the server-side session.
     */
    close(): Promise<void>;
}

export type { StreamingConnectionOptions };
