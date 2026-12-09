import type {
    IceCandidate,
    PeerConnectionController,
} from "./peer-connection-controller.js";

/**
 * Which part of an offer/answer exchange a description represents.
 */
export type SessionDescriptionType = "offer" | "answer" | "pranswer" | "rollback";

/**
 * One SDP offer, answer, provisional answer, or rollback.
 */
export interface SessionDescription {
    /**
     * Role of this description in the offer/answer exchange.
     */
    type: SessionDescriptionType;
    /**
     * Complete SDP payload.
     */
    sdp: string;
}

/**
 * One transport-independent signaling message.
 */
export type Signal =
    | {
          /**
           * Remote offer.
           */
          kind: "offer";
          /**
           * Offer description.
           */
          value: SessionDescription;
      }
    | {
          /**
           * Remote answer.
           */
          kind: "answer";
          /**
           * Answer description.
           */
          value: SessionDescription;
      }
    | {
          /**
           * Remote ICE candidate.
           */
          kind: "iceCandidate";
          /**
           * Candidate value.
           */
          value: IceCandidate;
      };

/**
 * Owns signaling stream I/O and SDP/ICE ordering.
 *
 * The channel accepts remote offers, answers, and candidates, and serializes
 * local descriptions and candidates through the peer controller's methods.
 */
export class SignalChannel {
    private readonly pendingCandidates: IceCandidate[] = [];
    private readonly unsubscribeCandidates: () => void;
    private remoteDescriptionSet = false;
    private closed = false;

    public constructor(
        private readonly signalWriter: WritableStreamDefaultWriter<Signal>,
        private readonly signalReader: ReadableStreamDefaultReader<Signal>,
        private readonly peer: PeerConnectionController,
        private readonly onClosed: () => void,
        private readonly onLocalSignal: (signal: Signal) => void,
    ) {
        // Subscribe once so every local ICE candidate is forwarded automatically.
        // The peer controller owns candidate generation; this class owns delivery.
        this.unsubscribeCandidates = peer.subscribeIceCandidates((candidate) => {
            if (!this.closed) {
                const signal: Signal = {
                    kind: "iceCandidate",
                    value: candidate,
                };
                this.onLocalSignal(signal);
                void this.signalWriter.write(signal).catch(() => {});
            }
        });
    }

    /**
     * Starts remote signal consumption and sends the browser's initial offer.
     */
    public async startAsOfferer(): Promise<void> {
        void this.consumeSignals();

        const offer = await this.peer.createOffer();
        await this.peer.setLocalDescription(offer);
        const signal: Signal = {
            kind: "offer",
            value: {
                type: "offer",
                sdp: offer.sdp ?? "",
            },
        };
        this.onLocalSignal(signal);
        await this.signalWriter.write(signal);
    }

    /**
     * Stops candidate forwarding and closes both halves of the signal stream.
     */
    public async close(): Promise<void> {
        if (this.closed) {
            return;
        }

        this.closed = true;
        this.unsubscribeCandidates();
        await Promise.allSettled([this.signalReader.cancel(), this.signalWriter.close()]);
    }

    private async consumeSignals(): Promise<void> {
        try {
            while (!this.closed) {
                const { done, value } = await this.signalReader.read();
                if (done) {
                    break;
                }

                await this.handleSignal(value);
            }
        } catch {
            // The provider may close the stream while the peer is already closing.
        } finally {
            // A remote stream ending without an explicit close means the session
            // can no longer negotiate and should release all local resources.
            if (!this.closed) {
                this.onClosed();
            }
        }
    }

    /**
     * Applies one remote signal received from an application-owned transport.
     */
    public async handleSignal(signal: Signal): Promise<void> {
        // ICE candidates may arrive before the answer. Queue them until a remote
        // description establishes the media sections they reference.
        switch (signal.kind) {
            case "offer":
                await this.applyRemoteDescription({
                    type: signal.value.type,
                    sdp: signal.value.sdp,
                });

                {
                    // Apply the remote offer first, then create and publish the
                    // complete answer in the same signal-processing step.
                    const answer = await this.peer.createAnswer();
                    await this.peer.setLocalDescription(answer);
                    const signal: Signal = {
                        kind: "answer",
                        value: {
                            type: "answer",
                            sdp: answer.sdp ?? "",
                        },
                    };
                    this.onLocalSignal(signal);
                    await this.signalWriter.write(signal);
                }

                break;
            case "answer":
                await this.applyRemoteDescription({
                    type: signal.value.type,
                    sdp: signal.value.sdp,
                });

                break;
            case "iceCandidate":
                if (this.remoteDescriptionSet) {
                    await this.peer.addIceCandidate(signal.value);
                } else {
                    this.pendingCandidates.push(signal.value);
                }

                break;
        }
    }

    private async applyRemoteDescription(description: RTCSessionDescriptionInit): Promise<void> {
        await this.peer.setRemoteDescription(description);
        this.remoteDescriptionSet = true;

        // Drain in arrival order now that the peer can accept the candidates.
        for (const candidate of this.pendingCandidates.splice(0)) {
            await this.peer.addIceCandidate(candidate);
        }
    }
}
