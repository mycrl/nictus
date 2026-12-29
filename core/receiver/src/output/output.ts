import type {
    AsyncFrameTextureProcessor,
    CanvasOutputProvider,
    FrameTextureProcessor,
    MediaSessionOutput,
    ViewportGeometry,
    VideoEnhancementState,
} from "./index";
import { EventEmitter, type EventSubscription, type TypedEventTarget } from "../events";
import { Logger } from "../logging";
import { WebAudioRenderer } from "./audio/renderer";
import { WebGpuVideoRenderer } from "./video/renderer";

interface MediaOutputEvents {
    error: Error;
    audiostatechange: boolean;
    enhancementstatechange: VideoEnhancementState;
}

/**
 * Coordinates WebGPU video presentation and Web Audio playback for one media
 * stream.
 *
 * The video and audio renderers own independent resources. This service binds
 * inbound tracks, routes each track to its renderer, and owns the combined
 * output lifecycle.
 */
export interface MediaOutput extends TypedEventTarget<MediaOutputEvents> {}

export class MediaOutput extends EventEmitter<MediaOutput> {
    private attachedStream?: MediaStream;
    private streamListeners?: EventSubscription;
    private readonly videoListeners: ReturnType<WebGpuVideoRenderer["on"]>;
    private readonly audioStateSubscription: EventSubscription;
    private closing?: Promise<void>;
    private closed = false;

    private constructor(
        private readonly video: WebGpuVideoRenderer,
        private readonly audio: WebAudioRenderer,
    ) {
        super();

        this.videoListeners = this.video.on({
            error: (error) => {
                this.emit("error", error);
            },
            enhancementstatechange: (state) => {
                this.emit("enhancementstatechange", state);
            },
        });

        this.audioStateSubscription = this.audio.on({
            audiostatechange: (enabled) => {
                this.emit("audiostatechange", enabled);
            },
        }).audiostatechange;
    }

    /**
     * Creates the WebGPU video renderer for the application canvas and its
     * paired Web Audio renderer.
     */
    public static async create(
        provideOutput: CanvasOutputProvider,
        processor?: FrameTextureProcessor,
        asyncProcessors: readonly AsyncFrameTextureProcessor[] = [],
    ): Promise<MediaOutput> {
        const video = await WebGpuVideoRenderer.create(provideOutput, processor, asyncProcessors);

        try {
            return new MediaOutput(video, new WebAudioRenderer());
        } catch (error) {
            Logger.error("render", "Web Audio renderer initialization failed", {
                error,
            });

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
     * Returns the current state of the optional asynchronous video enhancer.
     */
    public get videoEnhancementState(): VideoEnhancementState {
        return this.video.videoEnhancementState;
    }

    /**
     * Enables or bypasses asynchronous video enhancement for future frames.
     */
    public setVideoEnhancementEnabled(enabled: boolean): Promise<void> {
        return this.video.setVideoEnhancementEnabled(enabled);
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
        this.streamListeners = new EventEmitter(stream).on({
            addtrack: (event) => {
                this.attachTrackInternal(event.track);
            },
            removetrack: (event) => {
                this.detachTrack(event.track);
            },
        });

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
     * Returns visible video geometry used to normalize absolute pointer input
     * and scale relative movement.
     */
    public viewportGeometry(element: HTMLElement): ViewportGeometry {
        return this.video.viewportGeometry(element);
    }

    /**
     * Detaches the stream and releases video, audio, and DOM observers.
     */
    public async close(): Promise<void> {
        if (this.closing) {
            return this.closing;
        }

        if (this.closed) {
            return;
        }

        this.closed = true;
        this.detachStream();
        this.videoListeners.dispose();
        this.audioStateSubscription.dispose();
        this.closing = Promise.all([this.video.close(), this.audio.close()]).then(() => {});

        return this.closing;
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

        this.streamListeners?.dispose();
        this.streamListeners = undefined;
        this.attachedStream = undefined;
    }
}
