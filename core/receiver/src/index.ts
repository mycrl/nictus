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
export type {
    MediaSessionOutput,
    RenderBackend,
    VideoOutputElement,
    VideoOutputKind,
    VideoOutputProvider,
    FrameTextureProcessor,
} from "./render/index";
export { MediaSession, MediaSessionConfig, MediaSessionMedia } from "./media/session";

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

/**
 * One console SDK instance and its application-owned session provider.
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
     *
     * The configuration owns an asynchronous output provider and selects the
     * render backend before negotiation. `auto` probes WebGPU and falls back
     * to native video; `webgpu` and `video` force the corresponding output.
     *
     * ```ts
     * const nictus = new Nictus(provider);
     * const session = await nictus.createMediaSession(
     *     new MediaSessionConfig({
     *         renderBackend: "webgpu",
     *         output: (kind) => {
     *             const element =
     *                 kind === "webgpu"
     *                     ? document.createElement("canvas")
     *                     : document.createElement("video");
     *             host.append(element);
     *
     *             return element;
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
