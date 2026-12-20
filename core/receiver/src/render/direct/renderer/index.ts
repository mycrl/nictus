import type { CanvasOutputProvider, FrameTextureProcessor, MediaSessionOutput } from "../../";
import type { InputGeometry } from "../../../input/index";
import { WebAudioRenderer } from "./audio";
import { WebGpuVideoRenderer } from "./video";

/**
 * Coordinates WebGPU video presentation and Web Audio playback for one media
 * stream.
 *
 * The video and audio renderers own independent resources. This class binds
 * the inbound MediaStream, routes each track to its renderer, and republishes
 * their lifecycle events to the output controller.
 */
export class MediaRenderer extends EventTarget {
    private attachedStream?: MediaStream;
    private closed = false;

    private constructor(
        private readonly video: WebGpuVideoRenderer,
        private readonly audio: WebAudioRenderer,
    ) {
        super();
        this.video.addEventListener("error", this.handleVideoError);
        this.audio.addEventListener("audiostatechange", this.handleAudioStateChange);
    }

    /**
     * Initializes both renderers and attaches them to the application canvas.
     */
    public static async create(
        provideOutput: CanvasOutputProvider,
        processor?: FrameTextureProcessor,
    ): Promise<MediaRenderer> {
        const video = await WebGpuVideoRenderer.create(provideOutput, processor);

        try {
            return new MediaRenderer(video, new WebAudioRenderer());
        } catch (error) {
            await video.close();

            throw error;
        }
    }

    /**
     * Application-owned canvas configured for WebGPU presentation.
     */
    public get output(): MediaSessionOutput {
        return this.video.output;
    }

    /**
     * Returns whether audible playback has been requested.
     */
    public get isAudioEnabled(): boolean {
        return this.audio.isEnabled;
    }

    /**
     * Binds inbound tracks and listens for tracks added after negotiation.
     */
    public attachStream(stream: MediaStream): void {
        if (this.closed || this.attachedStream === stream) {
            return;
        }

        this.detachStream();
        this.attachedStream = stream;
        stream.addEventListener("addtrack", this.handleTrackAdded);
        stream.addEventListener("removetrack", this.handleTrackRemoved);

        for (const track of stream.getTracks()) {
            this.attachTrackInternal(track);
        }
    }

    /**
     * Adds one video or audio track without relying on MediaStream events.
     */
    public attachTrack(track: MediaStreamTrack): void {
        if (!this.closed) {
            this.attachTrackInternal(track);
        }
    }

    /**
     * Enables or disables Web Audio playback.
     */
    public setAudioEnabled(enabled: boolean): Promise<void> {
        return this.audio.setEnabled(enabled);
    }

    /**
     * Returns visible video geometry used to scale relative pointer input.
     */
    public inputGeometry(element: HTMLElement): InputGeometry {
        return this.video.inputGeometry(element);
    }

    /**
     * Detaches the stream and releases video, audio, and DOM observers.
     */
    public async close(): Promise<void> {
        if (this.closed) {
            return;
        }

        this.closed = true;
        const stream = this.attachedStream;
        if (stream) {
            stream.removeEventListener("addtrack", this.handleTrackAdded);
            stream.removeEventListener("removetrack", this.handleTrackRemoved);
            this.attachedStream = undefined;
        }

        this.video.removeEventListener("error", this.handleVideoError);
        this.audio.removeEventListener("audiostatechange", this.handleAudioStateChange);
        await Promise.all([this.video.close(), this.audio.close()]);
    }

    private attachTrackInternal(track: MediaStreamTrack): void {
        if (track.kind === "video") {
            this.video.attachTrack(track);
        } else if (track.kind === "audio") {
            this.audio.attachTrack(track);
        }
    }

    private detachTrack(track: MediaStreamTrack): void {
        if (track.kind === "video") {
            this.video.detachTrack(track);
        } else if (track.kind === "audio") {
            this.audio.detachTrack(track);
        }
    }

    private detachStream(): void {
        const stream = this.attachedStream;
        if (!stream) {
            return;
        }

        for (const track of stream.getTracks()) {
            this.detachTrack(track);
        }

        stream.removeEventListener("addtrack", this.handleTrackAdded);
        stream.removeEventListener("removetrack", this.handleTrackRemoved);
        this.attachedStream = undefined;
    }

    private readonly handleTrackAdded = (event: Event): void => {
        this.attachTrackInternal((event as MediaStreamTrackEvent).track);
    };

    private readonly handleTrackRemoved = (event: Event): void => {
        this.detachTrack((event as MediaStreamTrackEvent).track);
    };

    private readonly handleVideoError = (event: Event): void => {
        const { detail } = event as CustomEvent<Error>;
        this.dispatchEvent(new CustomEvent<Error>("error", { detail }));
    };

    private readonly handleAudioStateChange = (event: Event): void => {
        const { detail } = event as CustomEvent<boolean>;
        this.dispatchEvent(new CustomEvent<boolean>("audiostatechange", { detail }));
    };
}
