import type { EventSubscription } from "../events";
import { Logger } from "../logging";
import type { IceCandidate, PeerConnectionController } from "./peer";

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
           * Offer signal.
           */
          kind: "offer";
          /**
           * Offer description.
           */
          value: SessionDescription;
      }
    | {
          /**
           * Answer signal.
           */
          kind: "answer";
          /**
           * Answer description.
           */
          value: SessionDescription;
      }
    | {
          /**
           * ICE candidate signal.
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
    private readonly pendingLocalCandidates: IceCandidate[] = [];
    private readonly candidateSubscription: EventSubscription;
    private closing?: Promise<void>;
    private remoteDescriptionSet = false;
    private localDescriptionSent = false;
    private candidateWriteFailureLogged = false;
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
        this.candidateSubscription = peer.subscribeIceCandidates((candidate) => {
            if (this.closed) {
                return;
            }

            if (!this.localDescriptionSent) {
                this.pendingLocalCandidates.push(candidate);

                return;
            }

            this.publishLocalCandidate(candidate);
        });
    }

    /**
     * Starts remote signal consumption and sends the browser's initial offer.
     */
    public async startAsOfferer(): Promise<void> {
        Logger.info("signaling", "creating initial offer");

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
        this.flushPendingLocalCandidates();

        Logger.info("signaling", "initial offer sent");
    }

    /**
     * Stops candidate forwarding and closes both halves of the signal stream.
     */
    public close(): Promise<void> {
        if (this.closing) {
            return this.closing;
        }

        if (this.closed) {
            return Promise.resolve();
        }

        Logger.debug("signaling", "closing signal channel");

        this.closed = true;
        this.candidateSubscription.dispose();
        this.pendingLocalCandidates.length = 0;
        this.closing = Promise.allSettled([
            this.signalReader.cancel(),
            this.signalWriter.close(),
        ]).then(() => undefined);

        return this.closing;
    }

    private async consumeSignals(): Promise<void> {
        let failed = false;
        try {
            while (!this.closed) {
                const { done, value } = await this.signalReader.read();
                if (done) {
                    break;
                }

                await this.handleSignal(value);
            }
        } catch (error) {
            // The provider may close the stream while the peer is already closing.
            if (!this.closed) {
                failed = true;
                Logger.error("signaling", "signal stream failed", { error });
            }
        } finally {
            // A remote stream ending without an explicit close means the session
            // can no longer negotiate and should release all local resources.
            if (!this.closed) {
                if (!failed) {
                    Logger.warn("signaling", "signal stream ended; closing session");
                }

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
            case "offer": {
                Logger.info("signaling", "applying remote offer");

                await this.applyRemoteDescription(signal.value);

                // Apply the remote offer first, then create and publish the
                // complete answer in the same signal-processing step.
                const answer = await this.peer.createAnswer();
                await this.peer.setLocalDescription(answer);
                const answerSignal: Signal = {
                    kind: "answer",
                    value: {
                        type: "answer",
                        sdp: answer.sdp ?? "",
                    },
                };

                this.onLocalSignal(answerSignal);
                await this.signalWriter.write(answerSignal);
                this.flushPendingLocalCandidates();

                Logger.info("signaling", "answer sent");

                break;
            }
            case "answer":
                Logger.info("signaling", "applying remote answer");

                await this.applyRemoteDescription(signal.value);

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

    private flushPendingLocalCandidates(): void {
        this.localDescriptionSent = true;
        const candidates = this.pendingLocalCandidates.splice(0);

        for (const candidate of candidates) {
            this.publishLocalCandidate(candidate);
        }
    }

    private publishLocalCandidate(candidate: IceCandidate): void {
        const signal: Signal = {
            kind: "iceCandidate",
            value: candidate,
        };

        this.onLocalSignal(signal);
        void this.signalWriter.write(signal).catch((error: unknown) => {
            if (!this.closed && !this.candidateWriteFailureLogged) {
                this.candidateWriteFailureLogged = true;

                Logger.warn("signaling", "failed to write ICE candidate", {
                    error,
                });
            }
        });
    }

    private async applyRemoteDescription(description: SessionDescription): Promise<void> {
        await this.peer.setRemoteDescription(description);
        this.remoteDescriptionSet = true;

        // Drain in arrival order now that the peer can accept the candidates.
        const pendingCandidates = this.pendingCandidates.splice(0);
        if (pendingCandidates.length > 0) {
            Logger.debug("signaling", "flushing queued ICE candidates", {
                candidates: pendingCandidates.length,
            });
        }

        for (const candidate of pendingCandidates) {
            await this.peer.addIceCandidate(candidate);
        }
    }
}
