import { EventEmitter, type EventSubscription, type TypedEventTarget } from "../../../events";
import { Logger } from "../../../logging";

interface WebAudioRendererEvents {
    audiostatechange: boolean;
}

/**
 * Owns Web Audio playback for the current inbound audio track.
 *
 * A MediaStreamAudioSourceNode routes the WebRTC track directly into an
 * AudioDestinationNode without creating or mounting an HTML audio element.
 * The interactive latency hint favors low-latency remote interaction.
 */
export interface WebAudioRenderer extends TypedEventTarget<WebAudioRendererEvents> {}

export class WebAudioRenderer extends EventEmitter<WebAudioRenderer> {
    private readonly context: AudioContext;
    private readonly gain: GainNode;
    private source?: MediaStreamAudioSourceNode;
    private sourceStream?: MediaStream;
    private track?: MediaStreamTrack;
    private trackSubscription?: EventSubscription;
    private enabled = false;
    private closed = false;
    private generation = 0;

    public constructor() {
        super();
        this.context = new AudioContext({ latencyHint: "interactive" });
        this.gain = this.context.createGain();
        this.gain.gain.value = 0;
        this.gain.connect(this.context.destination);

        Logger.info("audio", "Web Audio renderer ready", {
            sampleRate: this.context.sampleRate,
            baseLatencyMs: this.context.baseLatency * 1000,
            state: this.context.state,
        });
    }

    /**
     * Returns whether audible playback has been requested.
     */
    public get isEnabled(): boolean {
        return this.enabled;
    }

    /**
     * Routes the supplied audio track through the persistent output graph.
     */
    public attachTrack(track: MediaStreamTrack): void {
        if (this.closed || track.kind !== "audio" || this.track === track) {
            return;
        }

        this.detachTrack();
        this.track = track;
        this.sourceStream = new MediaStream([track]);
        this.source = this.context.createMediaStreamSource(this.sourceStream);
        this.source.connect(this.gain);
        this.trackSubscription = new EventEmitter(track).on({
            ended: () => {
                this.detachTrack();
            },
        }).ended;

        Logger.debug("audio", "audio track attached", {
            trackId: track.id,
            label: track.label,
            muted: track.muted,
        });

        if (this.enabled) {
            const generation = ++this.generation;
            void this.resumePlayback(generation).catch(() => {});
        }
    }

    /**
     * Disconnects the current audio track without releasing its transport.
     */
    public detachTrack(track?: MediaStreamTrack): void {
        if (!this.track || (track && track !== this.track)) {
            return;
        }

        Logger.debug("audio", "audio track detached", {
            trackId: this.track.id,
        });

        this.generation += 1;
        this.setGain(false);
        this.trackSubscription?.dispose();
        this.trackSubscription = undefined;
        this.track = undefined;
        this.source?.disconnect();
        this.source = undefined;
        this.sourceStream = undefined;
    }

    /**
     * Starts or silences Web Audio playback.
     *
     * Enabling may reject when the browser blocks AudioContext startup outside
     * a user gesture. A rejected request restores the disabled state.
     */
    public async setEnabled(enabled: boolean): Promise<void> {
        if (this.closed) {
            throw new Error("the renderer is closed");
        }

        if (!enabled) {
            this.generation += 1;
            this.setGain(false);
            this.updateEnabled(false);

            return;
        }

        this.updateEnabled(true);
        const generation = ++this.generation;
        await this.resumePlayback(generation);
    }

    /**
     * Disconnects the output graph and closes the AudioContext.
     */
    public async close(): Promise<void> {
        if (this.closed) {
            return;
        }

        Logger.debug("audio", "closing Web Audio renderer");

        this.closed = true;
        this.generation += 1;
        this.enabled = false;
        this.detachTrack();
        this.gain.disconnect();

        try {
            if (this.context.state !== "closed") {
                await this.context.close();
            }
        } catch {
            // Teardown must not prevent the paired video renderer or the
            // media session from finishing shutdown.
        }
    }

    private async resumePlayback(generation: number): Promise<void> {
        try {
            if (this.context.state !== "running") {
                await this.context.resume();
            }
        } catch (error) {
            if (!this.closed && generation === this.generation) {
                Logger.warn("audio", "audio playback could not start", {
                    error,
                });

                this.setGain(false);
                this.updateEnabled(false);

                throw error;
            }

            return;
        }

        if (this.closed || generation !== this.generation || !this.enabled) {
            return;
        }

        this.setGain(true);
    }

    private setGain(enabled: boolean): void {
        this.gain.gain.value = enabled ? 1 : 0;
    }

    private updateEnabled(enabled: boolean): void {
        if (this.enabled === enabled) {
            return;
        }

        this.enabled = enabled;
        this.emit("audiostatechange", enabled);

        Logger.info("audio", "audio playback state changed", {
            enabled,
        });
    }
}
