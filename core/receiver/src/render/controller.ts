import type { InputGeometry } from "../input/index";
import type {
    CanvasOutputProvider,
    FrameTextureProcessor,
    MediaSessionOutput,
} from "./provider";
import { WebGpuVideoRenderer } from "./direct/renderer";

/**
 * Owns WebGPU canvas presentation for one session.
 *
 * The renderer is created once during session creation. Missing WebGPU
 * capabilities, invalid canvas elements, and other output contract errors
 * fail session creation directly.
 */
export class MediaOutputController extends EventTarget {
    private readonly renderer: WebGpuVideoRenderer;
    private closed = false;

    private constructor(renderer: WebGpuVideoRenderer) {
        super();
        this.renderer = renderer;
        this.renderer.addEventListener("error", this.handleRendererError);
        this.renderer.addEventListener("audiostatechange", this.handleAudioStateChange);
    }

    /**
     * Creates the canvas renderer for the current browser environment.
     */
    public static async create(
        provideOutput: CanvasOutputProvider,
        frameProcessor?: FrameTextureProcessor,
    ): Promise<MediaOutputController> {
        return new MediaOutputController(
            await WebGpuVideoRenderer.create(provideOutput, frameProcessor),
        );
    }

    /**
     * Application-owned canvas configured for WebGPU presentation.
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
     * Enables or disables audio presentation for the canvas renderer.
     */
    public setAudioEnabled(enabled: boolean): Promise<void> {
        return this.renderer.setAudioEnabled(enabled);
    }

    /**
     * Returns visible video geometry used to scale relative pointer input.
     */
    public inputGeometry(element: HTMLElement): InputGeometry {
        return this.renderer.inputGeometry(element);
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
