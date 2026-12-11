import { contentArea } from "../input/dom";
import type { InputGeometry } from "../input/index";
import type { MediaSessionOutput } from "./provider";

/**
 * Native video fallback for browsers without the WebGPU output stack.
 *
 * The application owns the video element. This renderer binds the inbound
 * MediaStream, manages autoplay and audio muting, and clears the binding when
 * the session closes.
 */
export class VideoOutputRenderer extends EventTarget {
    private readonly video: HTMLVideoElement;
    private stream?: MediaStream;
    private audioEnabled = false;
    private closed = false;

    public constructor(video: HTMLVideoElement) {
        super();
        this.video = video;
        this.video.autoplay = true;
        this.video.playsInline = true;
        this.video.muted = true;
    }

    /**
     * Selected backend and application-owned DOM element.
     */
    public get output(): MediaSessionOutput {
        return {
            kind: "video",
            element: this.video,
        };
    }

    /**
     * Returns whether audible playback has been requested.
     */
    public get isAudioEnabled(): boolean {
        return this.audioEnabled;
    }

    /**
     * Binds the inbound media stream to the fallback video element.
     */
    public attachStream(stream: MediaStream): void {
        if (this.closed) {
            return;
        }

        this.detachStream();
        this.stream = stream;
        stream.addEventListener("addtrack", this.handleTrackAdded);
        this.video.srcObject = stream;
        this.play();
    }

    /**
     * Notifies the fallback that a track is available.
     *
     * The video element consumes the stream directly, so no per-track action
     * is required after the stream binding.
     */
    public attachTrack(_track: MediaStreamTrack): void {}

    /**
     * Enables or disables audio emitted by the video element.
     */
    public async setAudioEnabled(enabled: boolean): Promise<void> {
        if (this.closed) {
            throw new Error("the video renderer is closed");
        }

        this.updateAudioEnabled(enabled);
        this.video.muted = !enabled;
        if (enabled) {
            try {
                await this.video.play();
            } catch (error) {
                this.updateAudioEnabled(false);
                this.video.muted = true;

                throw error;
            }
        }
    }

    /**
     * Returns visible video geometry used to scale relative pointer input.
     */
    public inputGeometry(_element: HTMLElement): InputGeometry {
        const area = contentArea(this.video);

        return {
            area,
            scaleX:
                area.width > 0 && this.video.videoWidth > 0
                    ? this.video.videoWidth / area.width
                    : 1,
            scaleY:
                area.height > 0 && this.video.videoHeight > 0
                    ? this.video.videoHeight / area.height
                    : 1,
        };
    }

    /**
     * Stops playback and clears the application-owned video element.
     */
    public close(): void {
        if (this.closed) {
            return;
        }

        this.closed = true;
        this.detachStream();
        this.video.pause();
        this.video.srcObject = null;
    }

    private detachStream(): void {
        this.stream?.removeEventListener("addtrack", this.handleTrackAdded);
        this.stream = undefined;
    }

    private play(): void {
        void this.video.play().catch(() => {});
    }

    private updateAudioEnabled(enabled: boolean): void {
        if (this.audioEnabled === enabled) {
            return;
        }

        this.audioEnabled = enabled;
        this.dispatchEvent(new CustomEvent<boolean>("audiostatechange", { detail: enabled }));
    }

    private readonly handleTrackAdded = (): void => {
        this.play();
    };
}
