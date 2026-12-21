import { EventEmitter, type EventSubscription, type TypedEventTarget } from "../events";
import { AdaptiveJitterBufferController } from "../jitter/index";
import type { HostCursorState } from "../input/index";
import { Logger } from "../logging";
import { PeerConnectionController } from "./peer";
import { SignalChannel, type Signal } from "./signaling";
import { StreamStatsReader, type StreamStats } from "./stats";
import type {
    MediaSessionBackendConfig,
    MediaSessionProvider,
    MediaSessionSignaling,
    SessionInfo,
    SessionParams,
} from "./index";

interface MediaSessionBackendEvents {
    connectionstatechange: RTCPeerConnectionState;
    close: undefined;
}

export interface MediaSessionBackend extends TypedEventTarget<MediaSessionBackendEvents> {}

export class MediaSessionBackend extends EventEmitter<MediaSessionBackend> {
    /**
     * Immutable session metadata supplied by the session provider.
     */
    public readonly session: SessionInfo;

    private readonly peer: PeerConnectionController;
    private readonly signaling: SignalChannel;
    private readonly stats: StreamStatsReader;
    private readonly adaptiveJitterBuffer: AdaptiveJitterBufferController;
    private readonly sessionSignaling: MediaSessionSignaling;
    private readonly connectionSubscription: EventSubscription;
    private closing?: Promise<void>;
    private started = false;
    private closed = false;

    private constructor(
        session: SessionInfo,
        signalWriter: WritableStreamDefaultWriter,
        signalReader: ReadableStreamDefaultReader,
        config: MediaSessionBackendConfig,
        sessionSignaling: MediaSessionSignaling,
    ) {
        super();

        this.session = session;
        this.sessionSignaling = sessionSignaling;

        // Jitter-buffer sampling reuses the same stats reader as application
        // subscribers. StreamStatsReader coalesces concurrent requests.
        this.adaptiveJitterBuffer = new AdaptiveJitterBufferController(
            config.adaptiveJitterBuffer,
            () => this.getStats(),
        );

        this.peer = new PeerConnectionController({
            iceServers: session.iceServers,
            rtcConfiguration: config.rtcConfiguration,
            iceCandidatePoolSize: config.iceCandidatePoolSize,
            audioEnabled: config.audioEnabled,
            jitterBuffer: this.adaptiveJitterBuffer,
        });

        this.stats = new StreamStatsReader(this.peer, this.adaptiveJitterBuffer);

        // SignalChannel receives remote signals and writes local descriptions
        // and ICE candidates. It closes the whole session when the remote stream
        // ends unexpectedly.
        this.signaling = new SignalChannel(
            signalWriter,
            signalReader,
            this.peer,
            () => void this.close(),
            (signal) => this.sessionSignaling.onSignal?.(signal),
        );

        this.connectionSubscription = this.peer.subscribeConnectionState((state) => {
            this.sessionSignaling.onStateChange?.(state);
            this.emit("connectionstatechange", state);

            // A failed peer cannot recover without a new negotiation or an ICE
            // restart, neither of which is part of this session lifecycle.
            // Close locally so a dead peer cannot survive into the next
            // connection attempt.
            if (state === "failed" || state === "closed") {
                Logger.warn("backend", "peer connection reached a terminal state", {
                    sessionId: session.id,
                    state,
                });
                void this.close();
            }
        });

        Logger.debug("backend", "session backend initialized", {
            sessionId: session.id,
            audioEnabled: config.audioEnabled,
            iceServers: session.iceServers.length,
            adaptiveJitterBuffer: this.adaptiveJitterBuffer.requestedTargetMs !== null,
        });
    }

    /**
     * Opens one provider session without starting negotiation.
     */
    public static async open(
        provider: MediaSessionProvider,
        params: SessionParams,
        config: MediaSessionBackendConfig,
        signaling: MediaSessionSignaling,
    ): Promise<MediaSessionBackend> {
        // The provider expects a readable signal stream. The writable half is
        // retained by SignalChannel for local offer, answer, and candidate data.
        Logger.info("backend", "opening provider session", {
            agent: params.agent,
            settings: params.settings,
        });

        const signals = new TransformStream();

        let connection;
        try {
            connection = await provider.createSession(params, signals.readable);
        } catch (error) {
            await signals.writable.abort(error).catch(() => {});

            Logger.error("backend", "provider failed to open session", {
                agent: params.agent,
                error,
            });

            throw error;
        }

        Logger.info("backend", "provider session ready", {
            sessionId: connection.session.id,
            agent: connection.session.agent,
            iceServers: connection.session.iceServers.length,
        });

        return new MediaSessionBackend(
            connection.session,
            signals.writable.getWriter(),
            connection.output.getReader(),
            config,
            signaling,
        );
    }

    /**
     * Starts the browser offer for this session.
     */
    public async start(): Promise<void> {
        if (this.closed) {
            throw new Error("media session is closed");
        }

        if (this.started) {
            return;
        }

        Logger.info("backend", "starting initial offer", {
            sessionId: this.session.id,
        });

        this.started = true;

        try {
            await this.signaling.startAsOfferer();
        } catch (error) {
            Logger.error("backend", "initial negotiation failed", {
                sessionId: this.session.id,
                error,
            });

            await this.close();

            throw error;
        }
    }

    /**
     * Applies one remote signaling message.
     */
    public async onSignal(signal: Signal): Promise<void> {
        if (this.closed) {
            throw new Error("media session is closed");
        }

        await this.signaling.handleSignal(signal);
    }

    /**
     * Returns inbound audio and video tracks.
     */
    public get mediaStream(): MediaStream {
        return this.peer.getMediaStream();
    }

    /**
     * Returns the aggregate peer-connection state.
     */
    public get connectionState(): RTCPeerConnectionState {
        return this.peer.getConnectionState();
    }

    /**
     * Returns whether this session has completed shutdown.
     */
    public get isClosed(): boolean {
        return this.closed;
    }

    /**
     * Returns the current input data-channel state.
     */
    public getInputChannelState(): RTCDataChannelState {
        return this.peer.getInputChannelState();
    }

    /**
     * Subscribes to input-channel readiness without exposing the channel.
     */
    public subscribeInputChannelState(
        listener: (state: RTCDataChannelState) => void,
    ): EventSubscription {
        return this.peer.subscribeInputChannelState(listener);
    }

    /**
     * Subscribes to host cursor visibility without exposing the data channel.
     */
    public subscribeHostCursorState(listener: (state: HostCursorState) => void): EventSubscription {
        return this.peer.subscribeHostCursorState(listener);
    }

    /**
     * Subscribes to inbound media tracks and emits tracks already received.
     */
    public subscribeMediaTracks(listener: (track: MediaStreamTrack) => void): EventSubscription {
        return this.peer.subscribeMediaTracks(listener);
    }

    /**
     * Sends one encoded input message.
     *
     * Returns `false` when the session is closed or the data channel is not
     * open. The caller owns input encoding.
     */
    public sendInput(message: Uint8Array): boolean {
        return !this.closed && this.peer.sendInput(message);
    }

    /**
     * Returns normalized inbound video and network statistics.
     */
    public async getStats(): Promise<StreamStats | undefined> {
        if (this.closed) {
            return undefined;
        }

        return this.stats.get();
    }

    /**
     * Closes signaling, peer media, and jitter-buffer observers exactly once.
     */
    public close(): Promise<void> {
        if (this.closing) {
            return this.closing;
        }

        if (this.closed) {
            return Promise.resolve();
        }

        this.closed = true;

        Logger.debug("backend", "closing session backend", {
            sessionId: this.session.id,
        });

        // Stop receiving external state before cancelling signal streams. Once
        // signaling is closed, no collaborator can emit into a half-closed
        // session. Start signaling cancellation, close the peer immediately,
        // and only then wait for asynchronous stream shutdown. Renderer work
        // must never delay releasing WebRTC resources.
        this.connectionSubscription.dispose();
        const signalingClosed = this.signaling.close();

        this.peer.close();
        this.adaptiveJitterBuffer.close();
        this.closing = signalingClosed;
        this.emit("close");

        return this.closing;
    }
}
