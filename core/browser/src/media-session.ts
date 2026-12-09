import {
    ConnectionInputController,
    type StreamingInputOptions,
} from "./connection-input-controller.js";
import type { MouseMode } from "./input/index.js";
import { MediaSessionBackend } from "./session/backend.js";
import {
    type MediaSessionBackendConfig,
    type MediaSessionProvider,
    type MediaSessionSignaling,
    type MediaSessionState,
    type SessionInfo,
    type SessionParams,
    type Signal,
    type StreamStats,
} from "./session/index.js";
import { StatsSampler, type StreamStatsSubscriptionOptions } from "./stats-sampler.js";

/**
 * Configuration for one browser media session.
 */
export class MediaSessionConfig implements MediaSessionBackendConfig {
    /**
     * Whether to create and advertise an outgoing audio track.
     */
    public audioEnabled = false;
    /**
     * Number of ICE candidates gathered before a local description is set.
     */
    public iceCandidatePoolSize = 4;
    /**
     * Additional peer-connection options.
     */
    public rtcConfiguration?: MediaSessionBackendConfig["rtcConfiguration"];
    /**
     * Adaptive inbound jitter-buffer configuration.
     */
    public adaptiveJitterBuffer?: MediaSessionBackendConfig["adaptiveJitterBuffer"];
    /**
     * Keyboard and pointer behavior applied when input capture starts.
     */
    public input?: StreamingInputOptions;

    /**
     * Creates a configuration with browser streaming defaults.
     */
    public constructor(values: Partial<MediaSessionConfig> = {}) {
        Object.assign(this, values);
    }
}

/**
 * Input, media output, and statistics for one active session.
 *
 * The handle keeps session media collaborators together while the owning
 * {@link MediaSession} owns WebRTC signaling and shutdown.
 */
export class MediaSessionMedia extends EventTarget {
    private readonly stats: StatsSampler;
    private readonly input: ConnectionInputController;

    public constructor(
        private readonly backend: MediaSessionBackend,
        options: StreamingInputOptions = {},
    ) {
        super();
        this.stats = new StatsSampler(() => backend.getStats());
        this.input = new ConnectionInputController(backend, options);
        this.input.addEventListener("controlchange", this.handleControlChange);
        this.input.addEventListener("mousemodechange", this.handleMouseModeChange);
    }

    /**
     * Returns inbound audio and video tracks.
     */
    public get stream(): MediaStream {
        return this.backend.mediaStream;
    }

    /**
     * Returns whether the peer is connected and able to deliver media.
     */
    public get isActive(): boolean {
        return !this.backend.isClosed && this.backend.connectionState === "connected";
    }

    /**
     * Attaches the DOM element that receives keyboard and pointer input.
     */
    public attachInput(element: HTMLElement, options?: StreamingInputOptions): void {
        this.input.attachInput(element, options);
    }

    /**
     * Detaches input collection without affecting media delivery.
     */
    public detachInput(): void {
        this.input.detachInput();
    }

    /**
     * Enables or disables browser-to-node input collection.
     */
    public setControlEnabled(enabled: boolean): void {
        this.input.setControlEnabled(enabled);
    }

    /**
     * Selects absolute desktop or relative pointer movement.
     */
    public setMouseMode(mode: MouseMode): void {
        this.input.setMouseMode(mode);
    }

    /**
     * Subscribes to periodically sampled stream statistics.
     */
    public subscribeStats(
        listener: (stats: StreamStats) => void,
        options: StreamStatsSubscriptionOptions = {},
    ): () => void {
        return this.stats.subscribe(listener, options);
    }

    /**
     * Stops media-side observers without closing signaling or the peer.
     */
    public close(): void {
        this.input.removeEventListener("controlchange", this.handleControlChange);
        this.input.removeEventListener("mousemodechange", this.handleMouseModeChange);
        this.stats.stop();
        this.input.close();
    }

    private readonly handleControlChange = (event: Event): void => {
        const { detail } = event as CustomEvent<boolean>;
        this.dispatchEvent(new CustomEvent<boolean>("controlchange", { detail }));
    };

    private readonly handleMouseModeChange = (event: Event): void => {
        const { detail } = event as CustomEvent<MouseMode>;
        this.dispatchEvent(new CustomEvent<MouseMode>("mousemodechange", { detail }));
    };
}

/**
 * One active browser media session.
 *
 * The session mirrors the native SDK lifecycle: create, optionally negotiate
 * with {@link start}, consume {@link media}, add session-level signaling
 * callbacks, and close. DOM ownership remains with the application.
 */
export class MediaSession extends EventTarget {
    public readonly session: SessionInfo;
    public readonly media: MediaSessionMedia;

    private stateValue: MediaSessionState;
    private closed = false;

    private constructor(
        private readonly backend: MediaSessionBackend,
        config: MediaSessionConfig,
    ) {
        super();
        this.session = backend.session;
        this.stateValue = toMediaSessionState(backend.connectionState);
        this.media = new MediaSessionMedia(backend, config.input);
        this.backend.addEventListener(
            "connectionstatechange",
            this.handleConnectionStateChange,
        );
        this.backend.addEventListener("close", this.handleSessionClose);
    }

    /**
     * Opens one provider-backed session without starting negotiation.
     */
    public static async open(
        provider: MediaSessionProvider,
        config: MediaSessionConfig,
        params: SessionParams,
        signaling: MediaSessionSignaling,
    ): Promise<MediaSession> {
        const backend = await MediaSessionBackend.open(
            provider,
            params,
            config,
            signaling,
        );

        return new MediaSession(backend, config);
    }

    /**
     * Returns the normalized session state.
     */
    public get state(): MediaSessionState {
        return this.stateValue;
    }

    /**
     * Returns whether this session has completed shutdown.
     */
    public get isClosed(): boolean {
        return this.closed;
    }

    /**
     * Starts the initial offer when this browser peer is the offerer.
     */
    public async start(): Promise<void> {
        await this.backend.start();
    }

    /**
     * Applies one remote signal when the application owns signal delivery.
     */
    public async onSignal(signal: Signal): Promise<void> {
        await this.backend.onSignal(signal);
    }

    /**
     * Closes input, signaling, media, and peer resources exactly once.
     */
    public async close(): Promise<void> {
        if (this.closed) {
            return;
        }

        this.closed = true;
        this.backend.removeEventListener(
            "connectionstatechange",
            this.handleConnectionStateChange,
        );
        this.backend.removeEventListener("close", this.handleSessionClose);
        this.media.close();
        await this.backend.close();
        this.dispatchEvent(new Event("close"));
    }

    private readonly handleConnectionStateChange = (): void => {
        this.stateValue = toMediaSessionState(this.backend.connectionState);
        this.dispatchEvent(
            new CustomEvent<MediaSessionState>("statechange", {
                detail: this.stateValue,
            }),
        );
    };

    private readonly handleSessionClose = (): void => {
        void this.close();
    };
}

function toMediaSessionState(state: RTCPeerConnectionState): MediaSessionState {
    return state;
}
