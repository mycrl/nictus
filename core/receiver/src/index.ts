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
    Signal,
    StreamStats,
} from "./session/index";
export type { AdaptiveJitterBufferOptions } from "./rtc/jitter/index";
export type { StreamStatsSubscriptionOptions } from "./session/stats";
export type { StreamingInputOptions } from "./input/session";
export type { MediaSessionConfigOptions } from "./session/config";
export { EventEmitter } from "./events";
export type { EventSubscription, TypedEventTarget } from "./events";
export type {
    AsyncFrameTextureProcessor,
    CanvasOutputProvider,
    FrameTextureProcessor,
    MediaSessionOutput,
    VideoEnhancementState,
} from "./output/index";
export { VideoEnhancementUnavailableError } from "./output/index";
export { VideoEnhancer, type VideoEnhancerOptions } from "./output/video/enhancement";
export {
    MediaSession,
    MediaSessionMedia,
} from "./session/session";
export { MediaSessionConfig } from "./session/config";
export { Logger, type LogLevel } from "./logging";

/**
 * Public console SDK entry point.
 *
 * Discovery and application transport types are owned by the integrating
 * application. Streaming, input, and adaptive jitter-buffer APIs are exposed
 * through this package and its `@nictus/core/session` and
 * `@nictus/core/input` subpaths.
 */
import { MediaSession } from "./session/session";
import type { MediaSessionConfig } from "./session/config";
import type { MediaSessionProvider, MediaSessionSignaling } from "./session/index";
import { Logger } from "./logging";

/**
 * One browser media-session registry.
 *
 * The instance tracks sessions created through {@link createMediaSession}.
 * Discovery, authentication, routing, and signaling transport remain owned by
 * the embedding application.
 */
export class Nictus {
    private readonly sessions = new Map<string, MediaSession>();
    private closing?: Promise<void>;
    private closed = false;

    /**
     * Creates one media session without starting WebRTC negotiation.
     *
     * The configuration owns an asynchronous canvas provider. The SDK probes
     * WebGPU and configures the returned canvas before negotiation.
     * `provider` opens the application-owned signaling session for one stream.
     *
     * ```ts
     * const nictus = new Nictus();
     * const session = await nictus.createMediaSession(
     *     new MediaSessionConfig({
     *         output: () => {
     *             const canvas = document.createElement("canvas");
     *             host.append(canvas);
     *
     *             return canvas;
     *         },
     *     }),
     *     provider,
     * );
     * await session.start();
     * session.media.attachInput(session.media.output.element);
     * ```
     */
    public async createMediaSession(
        config: MediaSessionConfig,
        provider: MediaSessionProvider,
        signaling: MediaSessionSignaling = {},
    ): Promise<MediaSession> {
        if (this.closed) {
            throw new Error("Nictus instance is closed");
        }

        const session = await MediaSession.open(provider, config, signaling);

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
