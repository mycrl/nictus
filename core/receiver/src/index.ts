export type {
    IceCandidate,
    IceServer,
    MediaSessionConnection,
    MediaSessionProvider,
    MediaSessionRtcConfiguration,
    MediaSessionSignaling,
    MediaSessionState,
    SessionDescription,
    SessionDescriptionType,
    SessionInfo,
    SessionParams,
    Signal,
    VideoCodec,
    VideoResolution,
    VideoSettings,
    StreamStats,
} from "./session/index";
export type { AdaptiveJitterBufferOptions } from "./jitter/index";
export type { StreamStatsSubscriptionOptions } from "./connection/stats";
export type { StreamingInputOptions } from "./connection/input";
export type { MediaSessionConfigOptions } from "./media/session";
export { EventEmitter } from "./events";
export type { EventSubscription, TypedEventTarget } from "./events";
export type {
    AsyncFrameTextureProcessor,
    CanvasOutputProvider,
    FrameTextureProcessor,
    MediaSessionOutput,
    VideoEnhancementState,
} from "./render/index";
export { VideoEnhancementUnavailableError } from "./render/index";
export { VideoEnhancer, type VideoEnhancerOptions } from "./enhancement";
export { MediaSession, MediaSessionConfig, MediaSessionMedia } from "./media/session";
export { Logger, type LogLevel } from "./logging";

/**
 * Public console SDK entry point.
 *
 * Discovery and application transport types are owned by the integrating
 * application. Streaming, input, and adaptive jitter-buffer APIs are exposed
 * through this package and its `@nictus/core/session` and
 * `@nictus/core/input` subpaths.
 */
import { MediaSession, MediaSessionConfig } from "./media/session";
import type { MediaSessionProvider, MediaSessionSignaling, SessionParams } from "./session/index";
import { Logger } from "./logging";

/**
 * One console SDK instance and its application-owned session provider.
 *
 * The instance tracks sessions created through {@link createMediaSession}.
 * Discovery, authentication, previews, and provider disposal remain owned by
 * the embedding application.
 */
export class Nictus {
    private readonly sessions = new Map<string, MediaSession>();
    private closing?: Promise<void>;
    private closed = false;

    /**
     * Creates an SDK instance backed by an application-managed provider.
     */
    public constructor(private readonly provider: MediaSessionProvider) {}

    /**
     * Creates one media session without starting WebRTC negotiation.
     *
     * The configuration owns an asynchronous canvas provider. The SDK probes
     * WebGPU and configures the returned canvas before negotiation.
     *
     * ```ts
     * const nictus = new Nictus(provider);
     * const session = await nictus.createMediaSession(
     *     new MediaSessionConfig({
     *         output: () => {
     *             const canvas = document.createElement("canvas");
     *             host.append(canvas);
     *
     *             return canvas;
     *         },
     *     }),
     *     {
     *         agent: "agent-id",
     *         settings: {
     *             codec: "h264",
     *             resolution: { width: 1920, height: 1080 },
     *             fps: 60,
     *             bitrateKbps: 12_000,
     *         },
     *     },
     * );
     * await session.start();
     * session.media.attachInput(session.media.output.element);
     * ```
     */
    public async createMediaSession(
        config: MediaSessionConfig,
        params: SessionParams,
        signaling: MediaSessionSignaling = {},
    ): Promise<MediaSession> {
        if (this.closed) {
            throw new Error("Nictus instance is closed");
        }

        const session = await MediaSession.open(this.provider, config, params, signaling);

        if (this.closed) {
            await session.close();

            throw new Error("Nictus instance was closed while creating a session");
        }

        this.sessions.set(session.session.id, session);

        Logger.debug("sdk", "media session registered", {
            sessionId: session.session.id,
            sessions: this.sessions.size,
        });

        session.on({
            close: {
                listener: () => {
                    if (this.sessions.get(session.session.id) === session) {
                        this.sessions.delete(session.session.id);

                        Logger.debug("sdk", "media session unregistered", {
                            sessionId: session.session.id,
                            sessions: this.sessions.size,
                        });
                    }
                },
                once: true,
            },
        });

        return session;
    }

    /**
     * Returns one tracked session.
     */
    public getSession(sessionId: string): MediaSession | undefined {
        return this.sessions.get(sessionId);
    }

    /**
     * Closes one tracked session and removes it from the registry.
     */
    public async closeSession(sessionId: string): Promise<void> {
        const session = this.sessions.get(sessionId);

        this.sessions.delete(sessionId);

        await session?.close();
    }

    /**
     * Closes every tracked session while leaving the provider untouched.
     */
    public close(): Promise<void> {
        if (this.closing) {
            return this.closing;
        }

        if (this.closed) {
            return Promise.resolve();
        }

        this.closed = true;

        Logger.info("sdk", "closing receiver SDK", {
            sessions: this.sessions.size,
        });

        this.closing = Promise.allSettled(
            Array.from(this.sessions.values(), (session) => session.close()),
        ).then(() => {
            this.sessions.clear();
        });

        return this.closing;
    }
}
