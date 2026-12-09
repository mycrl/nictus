import type { Gateway } from "@nictus/gateway";

import { ConnectionInputController } from "./connection-input-controller.js";
import type { MouseMode } from "./input/index.js";
import { StreamingSession } from "./session/index.js";
import type { StreamStats } from "./session/index.js";
import { StatsSampler, type StreamStatsSubscriptionOptions } from "./stats-sampler.js";
import type { StreamingConnection } from "./streaming-connection.js";
import type {
    StreamingConnectionOptions,
    StreamingInputOptions,
    StreamRequest,
    StreamVideoSettings,
} from "./stream-types.js";

/**
 * Public connection facade over the low-level streaming session.
 *
 * This type intentionally coordinates collaborators instead of owning peer,
 * signaling, statistics, or DOM-input state directly.
 */
export class MediaConnection extends EventTarget implements StreamingConnection {
    public readonly id: string;
    public readonly nodeId: string;
    public readonly settings: StreamVideoSettings;

    private readonly stream: StreamingSession;
    private readonly stats: StatsSampler;
    private readonly input: ConnectionInputController;
    private closed = false;

    private constructor(
        stream: StreamingSession,
        request: StreamRequest,
        options: StreamingConnectionOptions,
    ) {
        super();
        this.stream = stream;
        this.id = stream.session.id;
        this.nodeId = stream.session.node;
        this.settings = {
            ...request.video,
            resolution: { ...request.video.resolution },
        };
        this.stats = new StatsSampler(() => stream.getStats());
        this.input = new ConnectionInputController(stream, options.input);

        // The facade forwards internal collaborator events so applications only
        // observe the stable StreamingConnection API.
        this.stream.addEventListener("connectionstatechange", this.handleConnectionStateChange);
        this.stream.addEventListener("close", this.handleSessionClose);
        this.input.addEventListener("controlchange", this.handleControlChange);
        this.input.addEventListener("mousemodechange", this.handleMouseModeChange);
    }

    public static async open(
        gateway: Gateway,
        request: StreamRequest,
        options: StreamingConnectionOptions,
    ): Promise<MediaConnection> {
        // Translate high-level application settings into the lower-level gateway
        // request once. The public connection keeps the original request shape.
        const stream = await StreamingSession.open(
            gateway,
            {
                node: request.nodeId,
                settings: {
                    codec: request.video.codec,
                    resolution: { ...request.video.resolution },
                    fps: request.video.frameRate,
                    bitrateKbps: request.video.bitrateKbps,
                },
            },
            {
                rtcConfiguration: options.rtcConfiguration,
                adaptiveJitterBuffer: options.adaptiveJitterBuffer,
            },
        );

        return new MediaConnection(stream, request, options);
    }

    public get mediaStream(): MediaStream {
        return this.stream.mediaStream;
    }

    public get connectionState(): RTCPeerConnectionState {
        return this.stream.connectionState;
    }

    public get isClosed(): boolean {
        return this.closed;
    }

    public attachInput(
        element: HTMLElement,
        options?: StreamingInputOptions,
    ): void {
        this.input.attachInput(element, options);
    }

    public detachInput(): void {
        this.input.detachInput();
    }

    public setControlEnabled(enabled: boolean): void {
        this.input.setControlEnabled(enabled);
    }

    public setMouseMode(mode: MouseMode): void {
        this.input.setMouseMode(mode);
    }

    public subscribeStats(
        listener: (stats: StreamStats) => void,
        options: StreamStatsSubscriptionOptions = {},
    ): () => void {
        return this.stats.subscribe(listener, options);
    }

    public async close(): Promise<void> {
        if (this.closed) {
            return;
        }

        this.closed = true;

        // Stop observers before tearing down their sources so late events cannot
        // call back into a half-closed connection.
        this.stream.removeEventListener("connectionstatechange", this.handleConnectionStateChange);
        this.stream.removeEventListener("close", this.handleSessionClose);
        this.input.removeEventListener("controlchange", this.handleControlChange);
        this.input.removeEventListener("mousemodechange", this.handleMouseModeChange);
        this.stats.stop();
        this.input.close();
        await this.stream.close();
        this.dispatchEvent(new Event("close"));
    }

    private readonly handleSessionClose = (): void => {
        // The low-level session can close before the application requests it.
        // Reuse the normal close path to stop stats and input exactly once.
        void this.close();
    };

    private readonly handleConnectionStateChange = (): void => {
        // Re-dispatch instead of exposing the internal peer or event target.
        this.dispatchEvent(
            new CustomEvent<RTCPeerConnectionState>("connectionstatechange", {
                detail: this.stream.connectionState,
            }),
        );
    };

    private readonly handleControlChange = (event: Event): void => {
        // Input state remains owned by ConnectionInputController. The public
        // facade only mirrors its event with the documented connection event.
        const { detail } = event as CustomEvent<boolean>;
        this.dispatchEvent(
            new CustomEvent<boolean>("controlchange", {
                detail,
            }),
        );
    };

    private readonly handleMouseModeChange = (event: Event): void => {
        // Mouse mode is likewise mirrored rather than exposing the input object.
        const { detail } = event as CustomEvent<MouseMode>;
        this.dispatchEvent(
            new CustomEvent<MouseMode>("mousemodechange", {
                detail,
            }),
        );
    };
}
