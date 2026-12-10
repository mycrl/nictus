import type { MediaSessionOutput, VideoOutputProvider, FrameTextureProcessor } from "./provider";
import { VideoOutputRenderer } from "./video";
import { WebGpuUnavailableError, WebGpuVideoRenderer } from "./direct/renderer";

type PresentationRenderer = WebGpuVideoRenderer | VideoOutputRenderer;

/**
 * Selects and owns the video presentation backend for one session.
 *
 * WebGPU is attempted first. Only capability and frame-processor
 * initialization failures select the native video fallback. Invalid elements
 * or other application contract errors fail session creation directly.
 */
export class MediaOutputController extends EventTarget {
    private readonly renderer: PresentationRenderer;
    private closed = false;

    private constructor(renderer: PresentationRenderer) {
        super();
        this.renderer = renderer;
        this.renderer.addEventListener("error", this.handleRendererError);
        this.renderer.addEventListener("audiostatechange", this.handleAudioStateChange);
    }

    /**
     * Creates the best available output for the current browser environment.
     */
    public static async create(
        provideOutput: VideoOutputProvider,
        frameProcessor?: FrameTextureProcessor,
    ): Promise<MediaOutputController> {
        try {
            return new MediaOutputController(
                await WebGpuVideoRenderer.create(provideOutput, frameProcessor),
            );
        } catch (error) {
            if (!(error instanceof WebGpuUnavailableError)) {
                throw error;
            }
        }

        const element = await provideOutput("video");
        if (!(element instanceof HTMLVideoElement)) {
            throw new TypeError("the video output provider must return a video element");
        }

        return new MediaOutputController(new VideoOutputRenderer(element));
    }

    /**
     * Selected backend and its application-owned element.
     */
    public get output(): MediaSessionOutput {
        return this.renderer.output;
    }

    /**
     * Returns whether audible playback has been requested.
     */
    public get isAudioEnabled(): boolean {
        return this.renderer.isAudioEnabled;
    }

    /**
     * Starts presenting tracks from the inbound media stream.
     */
    public attachStream(stream: MediaStream): void {
        this.renderer.attachStream(stream);
    }

    /**
     * Adds one track without waiting for a MediaStream event.
     */
    public attachTrack(track: MediaStreamTrack): void {
        this.renderer.attachTrack(track);
    }

    /**
     * Enables or disables audio presentation for the selected backend.
     */
    public setAudioEnabled(enabled: boolean): Promise<void> {
        return this.renderer.setAudioEnabled(enabled);
    }

    /**
     * Returns the visible video rectangle used for pointer coordinates.
     */
    public contentArea(element: HTMLElement): DOMRect {
        return this.renderer.contentArea(element);
    }

    /**
     * Releases presentation and DOM bindings while leaving the element mounted.
     */
    public async close(): Promise<void> {
        if (this.closed) {
            return;
        }

        this.closed = true;
        this.renderer.removeEventListener("error", this.handleRendererError);
        this.renderer.removeEventListener("audiostatechange", this.handleAudioStateChange);
        await this.renderer.close();
    }

    private readonly handleRendererError = (event: Event): void => {
        const { detail } = event as CustomEvent<Error>;
        this.dispatchEvent(new CustomEvent<Error>("error", { detail }));
    };

    private readonly handleAudioStateChange = (event: Event): void => {
        const { detail } = event as CustomEvent<boolean>;
        this.dispatchEvent(new CustomEvent<boolean>("audiostatechange", { detail }));
    };
}
