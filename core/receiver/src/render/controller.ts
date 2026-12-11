import type { InputGeometry } from "../input/index";
import type {
    FrameTextureProcessor,
    MediaSessionOutput,
    RenderBackend,
    VideoOutputProvider,
} from "./provider";
import { VideoOutputRenderer } from "./video";
import { WebGpuUnavailableError, WebGpuVideoRenderer } from "./direct/renderer";

type PresentationRenderer = WebGpuVideoRenderer | VideoOutputRenderer;

/**
 * Selects and owns the video presentation backend for one session.
 *
 * The requested backend is resolved once during session creation. `auto`
 * attempts WebGPU first and uses native video when the WebGPU stack is
 * unavailable. Explicit `webgpu` and `video` selections never fall through to
 * the other backend. Invalid elements or other application contract errors
 * fail session creation directly.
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
     * Creates the requested output for the current browser environment.
     */
    public static async create(
        provideOutput: VideoOutputProvider,
        renderBackend: RenderBackend = "auto",
        frameProcessor?: FrameTextureProcessor,
    ): Promise<MediaOutputController> {
        if (renderBackend === "video") {
            if (frameProcessor) {
                throw new TypeError("frame processors require the WebGPU render backend");
            }

            return new MediaOutputController(
                new VideoOutputRenderer(
                    await MediaOutputController.createVideoElement(provideOutput),
                ),
            );
        }

        if (renderBackend === "webgpu") {
            return new MediaOutputController(
                await WebGpuVideoRenderer.create(provideOutput, frameProcessor),
            );
        }

        try {
            return new MediaOutputController(
                await WebGpuVideoRenderer.create(provideOutput, frameProcessor),
            );
        } catch (error) {
            if (!(error instanceof WebGpuUnavailableError)) {
                throw error;
            }
        }

        return new MediaOutputController(
            new VideoOutputRenderer(await MediaOutputController.createVideoElement(provideOutput)),
        );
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

    private static async createVideoElement(
        provideOutput: VideoOutputProvider,
    ): Promise<HTMLVideoElement> {
        const element = await provideOutput("video");
        if (!(element instanceof HTMLVideoElement)) {
            throw new TypeError("the video output provider must return a video element");
        }

        return element;
    }
}
