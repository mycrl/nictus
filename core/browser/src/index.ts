/**
 * Public browser SDK entry point.
 *
 * Discovery and application transport types are owned by the integrating
 * application. Streaming, input, and adaptive jitter-buffer APIs are exposed
 * through this package and its `@nictus/core/session` and
 * `@nictus/core/input` subpaths.
 */
import { MediaSession, MediaSessionConfig } from "./media-session.js";
import type {
    MediaSessionProvider,
    MediaSessionSignaling,
    SessionParams,
} from "./session/index.js";

/**
 * One browser SDK instance and its application-owned session provider.
 *
 * The instance tracks sessions created through {@link createMediaSession}.
 * Discovery, authentication, previews, and provider disposal remain owned by
 * the embedding application.
 */
export class Nictus {
    private readonly sessions = new Map<string, MediaSession>();
    private closed = false;

    /**
     * Creates an SDK instance backed by an application-managed provider.
     */
    public constructor(private readonly provider: MediaSessionProvider) {}

    /**
     * Creates one media session without starting WebRTC negotiation.
     */
    public async createMediaSession(
        config: MediaSessionConfig = new MediaSessionConfig(),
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
        session.addEventListener("close", () => {
            if (this.sessions.get(session.session.id) === session) {
                this.sessions.delete(session.session.id);
            }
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
    public async close(): Promise<void> {
        if (this.closed) {
            return;
        }

        this.closed = true;
        await Promise.allSettled(Array.from(this.sessions.values(), (session) => session.close()));
        this.sessions.clear();
    }
}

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
} from "./session/index.js";
export type { AdaptiveJitterBufferOptions } from "./jitter/index.js";
export type { StreamStatsSubscriptionOptions } from "./stats-sampler.js";
export type { StreamingInputOptions } from "./connection-input-controller.js";
export { MediaSession, MediaSessionConfig, MediaSessionMedia } from "./media-session.js";
