import { EventEmitter, type EventSubscription, type TypedEventTarget } from "../events";
import { InputSession, type StreamingInputOptions } from "../input/session";
import { Logger } from "../logging";
import {
    MediaOutput,
    type MediaSessionOutput,
    type VideoEnhancementState,
} from "../output/index";
import { WebRtcSession } from "../rtc/session";
import {
    type MediaSessionProvider,
    type MediaSessionSignaling,
    type MediaSessionState,
    type SessionInfo,
    type Signal,
    type StreamStats,
} from "../rtc";
import { MediaSessionConfig } from "./config";
import { StatsSampler, type StreamStatsSubscriptionOptions } from "./stats";

interface MediaSessionMediaEvents {
    controlchange: boolean;
    hostcursorchange: boolean;
    pointercapturechange: boolean;
    audiostatechange: boolean;
    enhancementstatechange: VideoEnhancementState;
    error: Error;
}

interface MediaSessionEvents {
    statechange: MediaSessionState;
    error: Error;
    close: undefined;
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
 * - `enhancementstatechange` carries the optional video enhancement state.
 * - `error` carries a fatal renderer error in `detail`; the owning session
 *   closes itself after forwarding the same error.
 */
export interface MediaSessionMedia extends TypedEventTarget<MediaSessionMediaEvents> {}

export class MediaSessionMedia extends EventEmitter<MediaSessionMedia> {
    private readonly stats: StatsSampler;
    private readonly input: InputSession;
    private readonly inputListeners: ReturnType<InputSession["on"]>;
    private readonly outputListeners: ReturnType<MediaOutput["on"]>;
    private readonly mediaTrackSubscription: EventSubscription;
    private closing?: Promise<void>;
    private closed = false;

    public constructor(
        private readonly rtc: WebRtcSession,
        private readonly mediaOutput: MediaOutput,
        private readonly inputOptions: StreamingInputOptions = {},
        inputElement?: HTMLElement,
    ) {
        super();
        this.stats = new StatsSampler(() => rtc.getStats());
        this.input = new InputSession(rtc, inputOptions);

        this.inputListeners = this.input.on({
            controlchange: (enabled) => {
                this.emit("controlchange", enabled);
            },
            hostcursorchange: (visible) => {
                this.emit("hostcursorchange", visible);
            },
            pointercapturechange: (captured) => {
                this.emit("pointercapturechange", captured);
            },
        });

        this.outputListeners = this.mediaOutput.on({
            error: (error) => {
                this.emit("error", error);
            },
            audiostatechange: (enabled) => {
                this.emit("audiostatechange", enabled);
            },
            enhancementstatechange: (state) => {
                this.emit("enhancementstatechange", state);
            },
        });

        this.mediaOutput.attachStream(rtc.mediaStream);

        this.mediaTrackSubscription = rtc.subscribeMediaTracks((track) => {
            this.mediaOutput.attachTrack(track);
        });

        if (inputElement) {
            this.attachInput(inputElement);
        }
    }

    /**
     * Application-owned canvas configured for WebGPU presentation.
     */
    public get output(): MediaSessionOutput {
        return this.mediaOutput.output;
    }

    /**
     * Returns whether audible playback has been requested.
     */
    public get audioEnabled(): boolean {
        return this.mediaOutput.isAudioEnabled;
    }

    /**
     * Enables or disables audio playback through the session media renderer.
     *
     * Enabling audible playback may reject when the browser requires a fresh
     * user activation.
     */
    public setAudioEnabled(enabled: boolean): Promise<void> {
        return this.mediaOutput.setAudioEnabled(enabled);
    }

    /**
     * Returns whether asynchronous video enhancement is currently processing
     * frames.
     */
    public get videoEnhancementEnabled(): boolean {
        return this.mediaOutput.videoEnhancementState === "enabled";
    }

    /**
     * Returns the current lifecycle state of optional video enhancement.
     */
    public get videoEnhancementState(): VideoEnhancementState {
        return this.mediaOutput.videoEnhancementState;
    }

    /**
     * Lazily initializes and enables video enhancement, or bypasses it for
     * future frames. A pending processor keeps the current source texture
     * until it settles, but its result is discarded after disable.
     *
     * This operation is local to the browser receiver. It does not signal the
     * sender or recreate the peer connection. Initialization failure rejects
     * the promise and leaves the original video path active.
     *
     * ```ts
     * async function setEnhancement(
     *     media: MediaSessionMedia,
     *     enabled: boolean,
     * ): Promise<void> {
     *     try {
     *         await media.setVideoEnhancementEnabled(enabled);
     *     } catch {
     *         // Optional enhancement unavailable; original frames remain active.
     *     }
     * }
     * ```
     */
    public setVideoEnhancementEnabled(enabled: boolean): Promise<void> {
        return this.mediaOutput.setVideoEnhancementEnabled(enabled);
    }

    /**
     * Returns whether the peer is connected and able to deliver media.
     */
    public get isActive(): boolean {
        return !this.rtc.isClosed && this.rtc.connectionState === "connected";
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
                ((target) => this.mediaOutput.viewportGeometry(target)),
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
     * Enables or disables browser-to-agent input collection.
     */
    public setControlEnabled(enabled: boolean): void {
        this.input.setControlEnabled(enabled);
    }

    /**
     * Returns whether this session's attached input element currently owns
     * Pointer Lock.
     */
    public get pointerLockActive(): boolean {
        return this.input.pointerLockActive;
    }

    /**
     * Returns the latest host cursor visibility reported by the agent.
     *
     * The value defaults to `true` until the first host-state message arrives.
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
    public close(): Promise<void> {
        if (this.closing) {
            return this.closing;
        }

        if (this.closed) {
            return Promise.resolve();
        }

        this.closed = true;
        this.inputListeners.dispose();
        this.outputListeners.dispose();
        this.mediaTrackSubscription.dispose();
        this.stats.stop();
        this.input.close();

        Logger.debug("session", "closing media collaborators", {
            sessionId: this.rtc.session.id,
        });

        this.closing = this.mediaOutput.close();

        return this.closing;
    }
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
export interface MediaSession extends TypedEventTarget<MediaSessionEvents> {}

export class MediaSession extends EventEmitter<MediaSession> {
    public readonly session: SessionInfo;
    public readonly media: MediaSessionMedia;

    private stateValue: MediaSessionState;
    private readonly mediaErrorSubscription: EventSubscription;
    private readonly rtcListeners: ReturnType<WebRtcSession["on"]>;
    private closing?: Promise<void>;
    private closed = false;

    private constructor(
        private readonly rtc: WebRtcSession,
        config: MediaSessionConfig,
        output: MediaOutput,
        private readonly signaling: MediaSessionSignaling,
    ) {
        super();
        this.session = rtc.session;
        this.stateValue = rtc.connectionState;

        this.media = new MediaSessionMedia(
            rtc,
            output,
            config.input,
            config.inputElement,
        );

        this.mediaErrorSubscription = this.media.on({
            error: (error) => {
                if (this.closed) {
                    return;
                }

                try {
                    this.signaling.onError?.(error);
                } catch {
                    // Application callbacks must not prevent resource shutdown.
                }

                this.emit("error", error);
                void this.close();
            },
        }).error;

        this.rtcListeners = this.rtc.on({
            connectionstatechange: (state) => {
                this.stateValue = state;
                this.emit("statechange", this.stateValue);
            },
            close: () => {
                void this.close();
            },
        });
    }

    /**
     * Opens one provider-backed session without starting negotiation.
     */
    public static async open(
        provider: MediaSessionProvider,
        config: MediaSessionConfig,
        signaling: MediaSessionSignaling,
    ): Promise<MediaSession> {
        Logger.info("session", "opening media session");

        const output = await MediaOutput.create(
            config.output,
            config.frameProcessor,
            config.asyncFrameProcessors,
        );

        let rtc: WebRtcSession;
        try {
            rtc = await WebRtcSession.open(provider, config, signaling);
        } catch (error) {
            await output.close();

            throw error;
        }

        const session = new MediaSession(rtc, config, output, signaling);

        Logger.info("session", "media session opened", {
            sessionId: session.session.id,
            audioEnabled: config.audioEnabled,
            synchronousProcessors: config.frameProcessor ? 1 : 0,
            asynchronousProcessors: config.asyncFrameProcessors.length,
        });

        return session;
    }

    /**
     * Returns the normalized session state.
     */
    public get state(): MediaSessionState {
        return this.stateValue;
    }

    /**
     * Returns whether shutdown has been initiated.
     *
     * Shutdown can still be in progress when this is `true`; await
     * {@link close} when completion matters.
     */
    public get isClosed(): boolean {
        return this.closed;
    }

    /**
     * Starts the initial offer when this browser peer is the offerer.
     */
    public async start(): Promise<void> {
        Logger.info("session", "starting media negotiation", {
            sessionId: this.session.id,
        });

        await this.rtc.start();

        Logger.debug("session", "media negotiation started", {
            sessionId: this.session.id,
        });
    }

    /**
     * Applies one remote signal when the application owns signal delivery.
     */
    public async onSignal(signal: Signal): Promise<void> {
        await this.rtc.onSignal(signal);
    }

    /**
     * Closes input, signaling, media, and peer resources exactly once.
     */
    public close(): Promise<void> {
        if (this.closing) {
            return this.closing;
        }

        if (this.closed) {
            return Promise.resolve();
        }

        this.closed = true;
        this.mediaErrorSubscription.dispose();
        this.rtcListeners.dispose();

        Logger.debug("session", "closing media session", {
            sessionId: this.session.id,
        });

        // Both calls start synchronously. Backend close releases signaling and
        // the RTCPeerConnection before its first await, while media close drains
        // renderer and audio resources in parallel. A slow renderer therefore
        // cannot keep the WebRTC session alive for the next application
        // connection.
        const rtcClosed = this.rtc.close();
        const mediaClosed = this.media.close();

        this.closing = Promise.allSettled([mediaClosed, rtcClosed]).then((results) => {
            for (const result of results) {
                if (result.status === "rejected") {
                    Logger.warn("session", "media session resource cleanup failed", {
                        sessionId: this.session.id,
                        error: result.reason,
                    });
                }
            }

            Logger.info("session", "media session closed", {
                sessionId: this.session.id,
            });

            this.emit("close");
        });

        return this.closing;
    }
}
