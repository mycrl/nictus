import type { Gateway, Session, SessionParams } from "@nictus/gateway";

import {
    AdaptiveJitterBufferController,
    type AdaptiveJitterBufferOptions,
} from "../adaptive-jitter-buffer/index.js";
import { PeerConnectionController } from "./peer-connection-controller.js";
import { SignalChannel } from "./signal-channel.js";
import { StreamStatsReader, type StreamStats } from "./stream-stats.js";

export type { AdaptiveJitterBufferOptions } from "../adaptive-jitter-buffer/index.js";
export type { StreamStats } from "./stream-stats.js";

/**
 * RTCPeerConnection options that do not replace gateway-provided ICE servers.
 */
export type StreamingRtcConfiguration = Omit<Partial<RTCConfiguration>, "iceServers">;

/**
 * Optional low-level session configuration.
 */
export interface StreamingSessionOptions {
    /**
     * Additional peer-connection options.
     */
    rtcConfiguration?: StreamingRtcConfiguration;
    /**
     * Adaptive inbound jitter-buffer configuration.
     */
    adaptiveJitterBuffer?: AdaptiveJitterBufferOptions;
}

/**
 * One negotiated browser-to-node streaming session.
 *
 * The session coordinates signaling, the peer connection, input delivery, and
 * statistics. DOM rendering and input capture belong to the embedding
 * application.
 */
export class StreamingSession extends EventTarget {
    /**
     * Immutable session metadata supplied by the gateway.
     */
    public readonly session: Session;

    private readonly peer: PeerConnectionController;
    private readonly signaling: SignalChannel;
    private readonly stats: StreamStatsReader;
    private readonly adaptiveJitterBuffer: AdaptiveJitterBufferController;
    private readonly unsubscribeConnectionState: () => void;
    private closed = false;

    private constructor(
        session: Session,
        signalWriter: WritableStreamDefaultWriter,
        signalReader: ReadableStreamDefaultReader,
        options: StreamingSessionOptions,
    ) {
        super();
        this.session = session;

        // Jitter-buffer sampling reuses the same stats reader as application
        // subscribers. StreamStatsReader coalesces concurrent requests.
        this.adaptiveJitterBuffer = new AdaptiveJitterBufferController(
            options.adaptiveJitterBuffer,
            () => this.getStats(),
        );
        this.peer = new PeerConnectionController({
            iceServers: session.iceServers,
            rtcConfiguration: options.rtcConfiguration,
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
        );
        this.unsubscribeConnectionState = this.peer.subscribeConnectionState((state) => {
            this.dispatchEvent(
                new CustomEvent<RTCPeerConnectionState>("connectionstatechange", {
                    detail: state,
                }),
            );
        });
    }

    /**
     * Opens one gateway session and starts the browser offer.
     *
     * The returned session is fully negotiated before this promise resolves.
     */
    public static async open(
        gateway: Gateway,
        params: SessionParams,
        options: StreamingSessionOptions = {},
    ): Promise<StreamingSession> {
        // The gateway expects a readable signal stream. The writable half is
        // retained by SignalChannel for local offer, answer, and candidate data.
        const signals = new TransformStream();
        let connection;

        try {
            connection = await gateway.createSession(params, signals.readable);
        } catch (error) {
            await signals.writable.abort(error).catch(() => {});

            throw error;
        }

        const session = new StreamingSession(
            connection.session,
            signals.writable.getWriter(),
            connection.output.getReader(),
            options,
        );

        try {
            await session.signaling.startAsOfferer();

            return session;
        } catch (error) {
            await session.close();

            throw error;
        }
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
    ): () => void {
        return this.peer.subscribeInputChannelState(listener);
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
    public async close(): Promise<void> {
        if (this.closed) {
            return;
        }

        this.closed = true;

        // Stop receiving external state before cancelling signal streams. Once
        // signaling is closed, no collaborator can emit into a half-closed
        // session.
        this.unsubscribeConnectionState();
        await this.signaling.close();
        this.peer.close();
        this.adaptiveJitterBuffer.close();
        this.dispatchEvent(new Event("close"));
    }
}
