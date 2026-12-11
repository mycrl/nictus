import { decode } from "@msgpack/msgpack";

import type { AdaptiveJitterBufferController } from "../jitter/index";
import type { HostCursorState } from "../input/index";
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

type ConnectionStateListener = (state: RTCPeerConnectionState) => void;
type IceCandidateListener = (candidate: IceCandidate) => void;
type InputChannelStateListener = (state: RTCDataChannelState) => void;
type HostCursorStateListener = (state: HostCursorState) => void;
type MediaTrackListener = (track: MediaStreamTrack) => void;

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
export class PeerConnectionController {
    private readonly peer: RTCPeerConnection;
    private readonly mediaStream = new MediaStream();
    private readonly inputChannel: RTCDataChannel;
    private readonly connectionStateListeners = new Set<ConnectionStateListener>();
    private readonly iceCandidateListeners = new Set<IceCandidateListener>();
    private readonly inputChannelStateListeners = new Set<InputChannelStateListener>();
    private readonly hostCursorStateListeners = new Set<HostCursorStateListener>();
    private readonly mediaTrackListeners = new Set<MediaTrackListener>();
    private hostCursorState?: HostCursorState;
    private closed = false;

    public constructor(private readonly options: PeerConnectionControllerOptions) {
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

        this.peer.addEventListener("track", this.handleTrack);
        this.peer.addEventListener("icecandidate", this.handleIceCandidate);
        this.peer.addEventListener("connectionstatechange", this.handleConnectionStateChange);
        this.inputChannel.addEventListener("open", this.handleInputChannelState);
        this.inputChannel.addEventListener("closing", this.handleInputChannelState);
        this.inputChannel.addEventListener("close", this.handleInputChannelState);
        this.inputChannel.addEventListener("message", this.handleInputChannelMessage);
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
    public subscribeConnectionState(listener: ConnectionStateListener): () => void {
        this.connectionStateListeners.add(listener);
        listener(this.peer.connectionState);

        return () => this.connectionStateListeners.delete(listener);
    }

    /**
     * Subscribes to local ICE candidates for forwarding through signaling.
     */
    public subscribeIceCandidates(listener: IceCandidateListener): () => void {
        this.iceCandidateListeners.add(listener);

        return () => this.iceCandidateListeners.delete(listener);
    }

    /**
     * Subscribes to input-channel readiness and emits the current state.
     */
    public subscribeInputChannelState(listener: InputChannelStateListener): () => void {
        this.inputChannelStateListeners.add(listener);
        listener(this.inputChannel.readyState);

        return () => this.inputChannelStateListeners.delete(listener);
    }

    /**
     * Subscribes to host cursor visibility and emits the latest cached state.
     */
    public subscribeHostCursorState(listener: HostCursorStateListener): () => void {
        this.hostCursorStateListeners.add(listener);
        if (this.hostCursorState) {
            listener(this.hostCursorState);
        }

        return () => this.hostCursorStateListeners.delete(listener);
    }

    /**
     * Subscribes to inbound media tracks and emits tracks already received.
     */
    public subscribeMediaTracks(listener: MediaTrackListener): () => void {
        this.mediaTrackListeners.add(listener);
        for (const track of this.mediaStream.getTracks()) {
            listener(track);
        }

        return () => this.mediaTrackListeners.delete(listener);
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

        // Copy the caller's buffer before handing it to the browser. Input
        // producers commonly reuse their encoding buffers.
        const payload = new Uint8Array(message.byteLength);
        payload.set(message);

        try {
            this.inputChannel.send(payload);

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

        this.closed = true;
        this.peer.removeEventListener("track", this.handleTrack);
        this.peer.removeEventListener("icecandidate", this.handleIceCandidate);
        this.peer.removeEventListener("connectionstatechange", this.handleConnectionStateChange);
        this.inputChannel.removeEventListener("open", this.handleInputChannelState);
        this.inputChannel.removeEventListener("closing", this.handleInputChannelState);
        this.inputChannel.removeEventListener("close", this.handleInputChannelState);
        this.inputChannel.removeEventListener("message", this.handleInputChannelMessage);
        // Close input first so no new input callbacks race with peer teardown.
        this.inputChannel.close();
        this.peer.close();
        this.connectionStateListeners.clear();
        this.iceCandidateListeners.clear();
        this.inputChannelStateListeners.clear();
        this.hostCursorStateListeners.clear();
        this.mediaTrackListeners.clear();
    }

    private readonly handleTrack = (event: RTCTrackEvent): void => {
        if (!this.mediaStream.getTracks().some((track) => track.id === event.track.id)) {
            this.mediaStream.addTrack(event.track);
        }

        for (const listener of this.mediaTrackListeners) {
            try {
                listener(event.track);
            } catch {
                // One media consumer must not prevent track delivery to others.
            }
        }

        try {
            this.options.jitterBuffer.addReceiver(event.receiver);
        } catch {
            // Jitter-buffer tuning is optional and must never block media.
        }
    };

    private readonly handleIceCandidate = (event: RTCPeerConnectionIceEvent): void => {
        if (!event.candidate || this.closed) {
            return;
        }

        // Keep the WebRTC conversion inside this owner so callers receive only
        // transport-neutral IceCandidate values.
        const candidate = toRtcIceCandidate(event.candidate);
        for (const listener of this.iceCandidateListeners) {
            listener(candidate);
        }
    };

    private readonly handleConnectionStateChange = (): void => {
        for (const listener of this.connectionStateListeners) {
            listener(this.peer.connectionState);
        }
    };

    private readonly handleInputChannelState = (): void => {
        for (const listener of this.inputChannelStateListeners) {
            listener(this.inputChannel.readyState);
        }
    };

    private readonly handleInputChannelMessage = (event: MessageEvent<unknown>): void => {
        const state = decodeHostCursorState(event.data);
        if (!state || state.visible === this.hostCursorState?.visible) {
            return;
        }

        this.hostCursorState = state;
        for (const listener of this.hostCursorStateListeners) {
            listener(state);
        }
    };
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

    const visible = message.cursor.visible;

    return typeof visible === "boolean" ? { visible } : undefined;
}

function isRecord(value: unknown): value is Record<string, unknown> {
    return typeof value === "object" && value !== null;
}
