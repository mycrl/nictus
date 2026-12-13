import { ConnectionInputController, type StreamingInputOptions } from "../connection/input";
import {
    MediaOutputController,
    type MediaSessionOutput,
    type FrameTextureProcessor,
    type RenderBackend,
    type VideoOutputProvider,
} from "../render/index";
import { MediaSessionBackend } from "../session/backend";
import {
    type MediaSessionBackendConfig,
    type MediaSessionProvider,
    type MediaSessionSignaling,
    type MediaSessionState,
    type SessionInfo,
    type SessionParams,
    type Signal,
    type StreamStats,
} from "../session/index";
import { StatsSampler, type StreamStatsSubscriptionOptions } from "../connection/stats";

/**
 * Values accepted when creating one browser media session.
 */
export interface MediaSessionConfigOptions {
    /**
     * Supplies the canvas or video element requested by the selected backend.
     *
     * The provider receives only the element type selected by
     * {@link renderBackend}. The SDK does not request a fallback element when
     * the application forces a specific backend.
     */
    output: VideoOutputProvider;
    /**
     * Presentation backend selected before session negotiation.
     *
     * `auto` preserves the capability-based WebGPU probe and native video
     * fallback. `webgpu` requires canvas presentation, while `video` uses the
     * browser's native video playback path without creating a WebGPU device.
     *
     * Defaults to `auto`.
     */
    renderBackend?: RenderBackend;
    /**
     * Optional application WebGPU work inserted between decoding and final
     * presentation.
     *
     * Frame processors are supported only by the WebGPU backend. Selecting
     * `video` while supplying a processor rejects session creation, while
     * `auto` silently uses the native video fallback when WebGPU cannot
     * initialize.
     */
    frameProcessor?: FrameTextureProcessor;
    /**
     * Whether to negotiate inbound audio.
     */
    audioEnabled?: boolean;
    /**
     * Number of ICE candidates gathered before a local description is set.
     */
    iceCandidatePoolSize?: number;
    /**
     * Additional peer-connection options.
     */
    rtcConfiguration?: MediaSessionBackendConfig["rtcConfiguration"];
    /**
     * Adaptive inbound jitter-buffer configuration.
     */
    adaptiveJitterBuffer?: MediaSessionBackendConfig["adaptiveJitterBuffer"];
    /**
     * Keyboard and pointer behavior applied when input capture starts.
     */
    input?: StreamingInputOptions;
    /**
     * Element that receives browser input independently of the render output.
     *
     * Applications may supply a wrapper or any other layout element. Absolute
     * pointer coordinates still map to the visible video content. When omitted,
     * input remains detached until {@link MediaSessionMedia.attachInput} is
     * called.
     */
    inputElement?: HTMLElement;
}

/**
 * Configuration for one browser media session.
 *
 * ```ts
 * const config = new MediaSessionConfig({
 *     renderBackend: "webgpu",
 *     output: async (kind) => {
 *         if (kind === "webgpu") {
 *             const canvas = document.createElement("canvas");
 *             host.append(canvas);
 *
 *             return canvas;
 *         }
 *
 *         const video = document.createElement("video");
 *         host.append(video);
 *
 *         return video;
 *     },
 *     inputElement: document.querySelector("#input-layer") ?? undefined,
 * });
 * ```
 */
export class MediaSessionConfig implements MediaSessionBackendConfig {
    /**
     * Supplies the DOM element required by the selected video backend.
     */
    public readonly output: VideoOutputProvider;
    /**
     * Presentation backend selected before signaling starts.
     */
    public readonly renderBackend: RenderBackend;
    /**
     * Optional application WebGPU processing inserted before final
     * presentation. Used only by the WebGPU render backend.
     */
    public readonly frameProcessor?: FrameTextureProcessor;
    /**
     * Whether to negotiate inbound audio.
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
     * Optional layout element used for keyboard and pointer capture.
     */
    public inputElement?: HTMLElement;

    /**
     * Creates a configuration with browser streaming defaults.
     */
    public constructor(options: MediaSessionConfigOptions) {
        this.output = options.output;
        this.renderBackend = options.renderBackend ?? "auto";
        this.frameProcessor = options.frameProcessor;
        this.audioEnabled = options.audioEnabled ?? false;
        this.iceCandidatePoolSize = options.iceCandidatePoolSize ?? 4;
        this.rtcConfiguration = options.rtcConfiguration;
        this.adaptiveJitterBuffer = options.adaptiveJitterBuffer;
        this.input = options.input;
        this.inputElement = options.inputElement;
    }
}

/**
 * Input, media output, and statistics for one active session.
 *
 * The handle keeps session media collaborators together while the owning
 * {@link MediaSession} owns WebRTC signaling and shutdown.
 *
 * Events:
 * - `controlchange` carries the enabled state in `detail`.
 * - `hostcursorchange` carries host cursor visibility.
 * - `pointercapturechange` carries whether Pointer Lock is currently active.
 * - `audiostatechange` carries the requested audio playback state in `detail`.
 * - `error` carries a fatal renderer error in `detail`; the owning session
 *   closes itself after forwarding the same error.
 */
export class MediaSessionMedia extends EventTarget {
    private readonly stats: StatsSampler;
    private readonly input: ConnectionInputController;
    private readonly outputController: MediaOutputController;
    private readonly unsubscribeTracks: () => void;
    private closed = false;

    public constructor(
        private readonly backend: MediaSessionBackend,
        outputController: MediaOutputController,
        private readonly inputOptions: StreamingInputOptions = {},
        inputElement?: HTMLElement,
    ) {
        super();
        this.outputController = outputController;
        this.stats = new StatsSampler(() => backend.getStats());
        this.input = new ConnectionInputController(backend, inputOptions);
        this.input.addEventListener("controlchange", this.handleControlChange);
        this.input.addEventListener("hostcursorchange", this.handleHostCursorChange);
        this.input.addEventListener("pointercapturechange", this.handlePointerCaptureChange);
        this.outputController.addEventListener("error", this.handleOutputError);
        this.outputController.addEventListener("audiostatechange", this.handleAudioStateChange);
        this.outputController.attachStream(backend.mediaStream);

        this.unsubscribeTracks = backend.subscribeMediaTracks((track) => {
            this.outputController.attachTrack(track);
        });

        if (inputElement) {
            this.attachInput(inputElement);
        }
    }

    /**
     * Selected video backend and its application-owned DOM element.
     */
    public get output(): MediaSessionOutput {
        return this.outputController.output;
    }

    /**
     * Returns whether audible playback has been requested.
     */
    public get audioEnabled(): boolean {
        return this.outputController.isAudioEnabled;
    }

    /**
     * Enables or disables audio playback through the selected output backend.
     *
     * Enabling audible playback may reject when the browser requires a fresh
     * user activation.
     */
    public setAudioEnabled(enabled: boolean): Promise<void> {
        return this.outputController.setAudioEnabled(enabled);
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
        this.input.attachInput(element, {
            ...options,
            inputGeometry:
                options?.inputGeometry ??
                this.inputOptions.inputGeometry ??
                ((target) => this.outputController.inputGeometry(target)),
        });
    }

    /**
     * Detaches input collection without affecting media delivery.
     */
    public detachInput(): void {
        this.input.detachInput();
    }

    /**
     * Requests browser Keyboard Lock for the reserved keys used by remote input.
     *
     * Keyboard Lock only captures keys while the document is fullscreen. Call
     * this from the click or keyboard gesture that enters fullscreen, rather
     * than after waiting for `fullscreenchange`. Passing a custom list replaces
     * the default capture set for this request.
     *
     * Returns `false` when input capture is inactive, the browser does not
     * support Keyboard Lock, or the request is rejected.
     *
     * ```ts
     * async function enterStreamingFullscreen(
     *     host: HTMLElement,
     *     media: MediaSessionMedia,
     * ): Promise<void> {
     *     const locked = media.lockKeyboard();
     *     await host.requestFullscreen();
     *     await locked;
     * }
     * ```
     */
    public lockKeyboard(codes?: readonly string[]): Promise<boolean> {
        return this.input.lockKeyboard(codes);
    }

    /**
     * Releases any active Keyboard Lock request.
     *
     * Pointer Lock and input capture remain active.
     */
    public unlockKeyboard(): void {
        this.input.unlockKeyboard();
    }

    /**
     * Enables or disables browser-to-node input collection.
     */
    public setControlEnabled(enabled: boolean): void {
        this.input.setControlEnabled(enabled);
    }

    /**
     * Returns whether the browser currently owns Pointer Lock.
     */
    public get pointerLockActive(): boolean {
        return this.input.pointerLockActive;
    }

    /**
     * Returns whether Windows currently reports its cursor as visible.
     */
    public get hostCursorVisible(): boolean {
        return this.input.hostCursorVisible;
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
    public async close(): Promise<void> {
        if (this.closed) {
            return;
        }

        this.closed = true;

        this.input.removeEventListener("controlchange", this.handleControlChange);
        this.input.removeEventListener("hostcursorchange", this.handleHostCursorChange);
        this.input.removeEventListener("pointercapturechange", this.handlePointerCaptureChange);

        this.outputController.removeEventListener("error", this.handleOutputError);
        this.outputController.removeEventListener("audiostatechange", this.handleAudioStateChange);

        this.unsubscribeTracks();

        this.stats.stop();
        this.input.close();

        await this.outputController.close();
    }

    private readonly handleControlChange = (event: Event): void => {
        const { detail } = event as CustomEvent<boolean>;
        this.dispatchEvent(new CustomEvent<boolean>("controlchange", { detail }));
    };

    private readonly handleHostCursorChange = (event: Event): void => {
        const { detail } = event as CustomEvent<boolean>;
        this.dispatchEvent(new CustomEvent<boolean>("hostcursorchange", { detail }));
    };

    private readonly handlePointerCaptureChange = (event: Event): void => {
        const { detail } = event as CustomEvent<boolean>;
        this.dispatchEvent(new CustomEvent<boolean>("pointercapturechange", { detail }));
    };

    private readonly handleOutputError = (event: Event): void => {
        const { detail } = event as CustomEvent<Error>;
        this.dispatchEvent(new CustomEvent<Error>("error", { detail }));
    };

    private readonly handleAudioStateChange = (event: Event): void => {
        const { detail } = event as CustomEvent<boolean>;
        this.dispatchEvent(new CustomEvent<boolean>("audiostatechange", { detail }));
    };
}

/**
 * One active browser media session.
 *
 * The session mirrors the native SDK lifecycle: create, optionally negotiate
 * with {@link start}, consume {@link media}, add session-level signaling
 * callbacks, and close. DOM ownership remains with the application.
 *
 * Events:
 * - `statechange` carries {@link MediaSessionState} in `detail`.
 * - `error` carries a fatal media output error in `detail`.
 * - `close` is emitted after signaling, media, and peer resources close.
 */
export class MediaSession extends EventTarget {
    public readonly session: SessionInfo;
    public readonly media: MediaSessionMedia;

    private stateValue: MediaSessionState;
    private readonly signaling: MediaSessionSignaling;
    private closed = false;

    private constructor(
        private readonly backend: MediaSessionBackend,
        config: MediaSessionConfig,
        outputController: MediaOutputController,
        signaling: MediaSessionSignaling,
    ) {
        super();
        this.session = backend.session;
        this.signaling = signaling;
        this.stateValue = toMediaSessionState(backend.connectionState);

        this.media = new MediaSessionMedia(
            backend,
            outputController,
            config.input,
            config.inputElement,
        );

        this.media.addEventListener("error", this.handleMediaError);
        this.backend.addEventListener("connectionstatechange", this.handleConnectionStateChange);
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
        const outputController = await MediaOutputController.create(
            config.output,
            config.renderBackend,
            config.frameProcessor,
        );

        let backend: MediaSessionBackend;

        try {
            backend = await MediaSessionBackend.open(provider, params, config, signaling);
        } catch (error) {
            await outputController.close();

            throw error;
        }

        return new MediaSession(backend, config, outputController, signaling);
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

        this.backend.removeEventListener("connectionstatechange", this.handleConnectionStateChange);
        this.backend.removeEventListener("close", this.handleSessionClose);

        this.media.removeEventListener("error", this.handleMediaError);

        await this.media.close();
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

    private readonly handleMediaError = (event: Event): void => {
        if (this.closed) {
            return;
        }

        const { detail } = event as CustomEvent<Error>;
        try {
            this.signaling.onError?.(detail);
        } catch {
            // Application callbacks must not prevent resource shutdown.
        }

        this.dispatchEvent(new CustomEvent<Error>("error", { detail }));
        void this.close();
    };
}

function toMediaSessionState(state: RTCPeerConnectionState): MediaSessionState {
    return state;
}
