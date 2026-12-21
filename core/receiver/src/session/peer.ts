import { decode } from "@msgpack/msgpack";

import { EventEmitter, type EventSubscription, type TypedEventTarget } from "../events";
import type { AdaptiveJitterBufferController } from "../jitter/index";
import type { HostCursorState } from "../input/index";
import { Logger } from "../logging";
import type { MediaSessionRtcConfiguration } from "./index";

/**
 * One STUN or TURN endpoint supplied for a session.
 */
export interface IceServer {
    /**
     * STUN or TURN URLs.
     */
    urls: string[];
    /**
     * Optional TURN username.
     */
    username?: string;
    /**
     * Optional TURN credential.
     */
    credential?: string;
}

/**
 * One ICE candidate exchanged during signaling.
 */
export interface IceCandidate {
    /**
     * Candidate attribute line.
     */
    candidate: string;
    /**
     * Media section identifier.
     */
    sdpMid: string;
    /**
     * Zero-based media section index.
     */
    sdpMlineIndex: number;
}

interface PeerConnectionEvents {
    connectionstatechange: RTCPeerConnectionState;
    icecandidate: IceCandidate;
    inputchannelstate: RTCDataChannelState;
    hostcursorstate: HostCursorState;
    track: MediaStreamTrack;
}

interface PeerConnectionControllerOptions {
    iceServers: IceServer[];
    rtcConfiguration?: MediaSessionRtcConfiguration;
    iceCandidatePoolSize: number;
    audioEnabled: boolean;
    jitterBuffer: AdaptiveJitterBufferController;
}

/**
 * Owns the browser peer connection, inbound tracks, and input data channel.
 *
 * Signaling reads and writes are intentionally kept in SignalChannel. This
 * controller exposes observable state and peer operations through methods, so
 * callers never manipulate RTCPeerConnection directly.
 */
export interface PeerConnectionController extends TypedEventTarget<PeerConnectionEvents> {}

export class PeerConnectionController extends EventEmitter<PeerConnectionController> {
    private readonly peer: RTCPeerConnection;
    private readonly mediaStream = new MediaStream();
    private readonly inputChannel: RTCDataChannel;
    private readonly peerListeners: EventSubscription;
    private readonly inputChannelListeners: EventSubscription;
    private hostCursorState?: HostCursorState;
    private closed = false;

    public constructor(private readonly options: PeerConnectionControllerOptions) {
        super();

        // ICE servers always come from the session provider. Application options may add
        // transport policy, but cannot replace server-provided credentials.
        this.peer = new RTCPeerConnection({
            iceCandidatePoolSize: options.iceCandidatePoolSize,
            bundlePolicy: "max-bundle",
            ...options.rtcConfiguration,
            iceServers: options.iceServers.map(toRtcIceServer),
        });

        // Input is latency-sensitive and disposable. Ordered delivery is kept,
        // but retransmission is disabled so stale pointer events cannot queue.
        this.inputChannel = this.peer.createDataChannel("input", {
            ordered: true,
            maxRetransmits: 0,
        });

        this.inputChannel.binaryType = "arraybuffer";

        // Create receivers up front so the SDP advertises every enabled media
        // section before the first offer.
        this.peer.addTransceiver("video", { direction: "recvonly" });
        if (options.audioEnabled) {
            this.peer.addTransceiver("audio", { direction: "recvonly" });
        }

        this.peerListeners = new EventEmitter(this.peer).on({
            track: (event) => {
                if (!this.mediaStream.getTracks().some((track) => track.id === event.track.id)) {
                    this.mediaStream.addTrack(event.track);
                }

                Logger.info("peer", "remote media track received", {
                    trackId: event.track.id,
                    kind: event.track.kind,
                    label: event.track.label,
                    muted: event.track.muted,
                });

                this.emit("track", event.track);

                try {
                    this.options.jitterBuffer.addReceiver(event.receiver);
                } catch {
                    // Jitter-buffer tuning is optional and must never block media.
                }
            },
            icecandidate: (event) => {
                if (!event.candidate || this.closed) {
                    return;
                }

                // Keep the WebRTC conversion inside this owner so callers receive only
                // transport-neutral IceCandidate values.
                this.emit("icecandidate", toRtcIceCandidate(event.candidate));
            },
            connectionstatechange: () => {
                Logger.info("peer", "connection state changed", {
                    state: this.peer.connectionState,
                });

                this.emit("connectionstatechange", this.peer.connectionState);
            },
        });

        this.inputChannelListeners = new EventEmitter(this.inputChannel).on({
            open: () => {
                Logger.info("peer", "input channel opened");

                this.emit("inputchannelstate", this.inputChannel.readyState);
            },
            closing: () => {
                Logger.debug("peer", "input channel closing");

                this.emit("inputchannelstate", this.inputChannel.readyState);
            },
            close: () => {
                Logger.info("peer", "input channel closed");

                this.emit("inputchannelstate", this.inputChannel.readyState);
            },
            message: (event) => {
                const state = decodeHostCursorState(event.data);
                if (!state || state.visible === this.hostCursorState?.visible) {
                    return;
                }

                this.hostCursorState = state;
                this.emit("hostcursorstate", state);
            },
        });

        Logger.debug("peer", "peer connection created", {
            audioEnabled: options.audioEnabled,
            iceServers: options.iceServers.length,
            iceCandidatePoolSize: options.iceCandidatePoolSize,
            inputChannelState: this.inputChannel.readyState,
        });
    }

    /**
     * Returns the inbound media stream owned by this controller.
     */
    public getMediaStream(): MediaStream {
        return this.mediaStream;
    }

    /**
     * Returns the aggregate browser peer-connection state.
     */
    public getConnectionState(): RTCPeerConnectionState {
        return this.peer.connectionState;
    }

    /**
     * Returns the input data-channel state without exposing the channel.
     */
    public getInputChannelState(): RTCDataChannelState {
        return this.inputChannel.readyState;
    }

    /**
     * Returns whether native peer resources have been released.
     */
    public isClosed(): boolean {
        return this.closed;
    }

    /**
     * Subscribes to peer state changes and emits the current state immediately.
     */
    public subscribeConnectionState(
        listener: (state: RTCPeerConnectionState) => void,
    ): EventSubscription {
        const subscription = this.on({
            connectionstatechange: listener,
        }).connectionstatechange;
        listener(this.peer.connectionState);

        return subscription;
    }

    /**
     * Subscribes to local ICE candidates for forwarding through signaling.
     */
    public subscribeIceCandidates(listener: (candidate: IceCandidate) => void): EventSubscription {
        return this.on({
            icecandidate: listener,
        }).icecandidate;
    }

    /**
     * Subscribes to input-channel readiness and emits the current state.
     */
    public subscribeInputChannelState(
        listener: (state: RTCDataChannelState) => void,
    ): EventSubscription {
        const subscription = this.on({
            inputchannelstate: listener,
        }).inputchannelstate;
        listener(this.inputChannel.readyState);

        return subscription;
    }

    /**
     * Subscribes to host cursor visibility and emits the latest cached state.
     */
    public subscribeHostCursorState(listener: (state: HostCursorState) => void): EventSubscription {
        const subscription = this.on({
            hostcursorstate: listener,
        }).hostcursorstate;
        if (this.hostCursorState) {
            listener(this.hostCursorState);
        }

        return subscription;
    }

    /**
     * Subscribes to inbound media tracks and emits tracks already received.
     */
    public subscribeMediaTracks(listener: (track: MediaStreamTrack) => void): EventSubscription {
        const subscription = this.on({
            track: listener,
        }).track;
        for (const track of this.mediaStream.getTracks()) {
            listener(track);
        }

        return subscription;
    }

    public async createOffer(): Promise<RTCSessionDescriptionInit> {
        return this.peer.createOffer();
    }

    public async createAnswer(): Promise<RTCSessionDescriptionInit> {
        return this.peer.createAnswer();
    }

    public async setLocalDescription(description: RTCSessionDescriptionInit): Promise<void> {
        await this.peer.setLocalDescription(description);
    }

    public async setRemoteDescription(description: RTCSessionDescriptionInit): Promise<void> {
        await this.peer.setRemoteDescription(description);
    }

    public async addIceCandidate(candidate: RTCIceCandidateInit): Promise<void> {
        await this.peer.addIceCandidate(candidate);
    }

    public async getStats(): Promise<RTCStatsReport> {
        return this.peer.getStats();
    }

    /**
     * Sends one encoded input message when the channel is open.
     */
    public sendInput(message: Uint8Array): boolean {
        if (this.closed || this.inputChannel.readyState !== "open") {
            return false;
        }

        try {
            // Input producers commonly reuse their encoding buffers.
            this.inputChannel.send(new Uint8Array(message));

            return true;
        } catch {
            return false;
        }
    }

    /**
     * Removes listeners and releases the data channel and peer connection.
     */
    public close(): void {
        if (this.closed) {
            return;
        }

        Logger.debug("peer", "closing peer connection");

        this.closed = true;
        this.peerListeners.dispose();
        this.inputChannelListeners.dispose();

        // Close input first so no new input callbacks race with peer teardown.
        this.inputChannel.close();
        this.peer.close();
    }
}

function toRtcIceServer(server: IceServer): RTCIceServer {
    return {
        urls: server.urls,
        username: server.username,
        credential: server.credential,
    };
}

function toRtcIceCandidate(candidate: RTCIceCandidate): IceCandidate {
    return {
        candidate: candidate.candidate,
        sdpMid: candidate.sdpMid ?? "",
        sdpMlineIndex: candidate.sdpMLineIndex ?? 0,
    };
}

function decodeHostCursorState(data: unknown): HostCursorState | undefined {
    const bytes =
        data instanceof ArrayBuffer
            ? new Uint8Array(data)
            : ArrayBuffer.isView(data)
              ? new Uint8Array(data.buffer, data.byteOffset, data.byteLength)
              : undefined;
    if (!bytes) {
        return undefined;
    }

    let message: unknown;
    try {
        message = decode(bytes);
    } catch {
        return undefined;
    }

    if (!isRecord(message) || !isRecord(message.cursor)) {
        return undefined;
    }

    return typeof message.cursor.visible === "boolean"
        ? { visible: message.cursor.visible }
        : undefined;
}

function isRecord(value: unknown): value is Record<string, unknown> {
    return typeof value === "object" && value !== null;
}
