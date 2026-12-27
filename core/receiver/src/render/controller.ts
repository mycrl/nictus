import type { InputGeometry } from "../input/index";
import { EventEmitter, type TypedEventTarget } from "../events";
import type {
    AsyncFrameTextureProcessor,
    CanvasOutputProvider,
    FrameTextureProcessor,
    MediaSessionOutput,
    VideoEnhancementState,
} from "./";
import { MediaRenderer } from "./direct/renderer";

interface MediaOutputControllerEvents {
    error: Error;
    audiostatechange: boolean;
    enhancementstatechange: VideoEnhancementState;
}

/**
 * Owns WebGPU video presentation and Web Audio playback for one session.
 *
 * The renderer is created once during session creation. Missing WebGPU
 * capabilities, invalid canvas elements, and other output contract errors
 * fail session creation directly.
 */
export interface MediaOutputController
    extends TypedEventTarget<MediaOutputControllerEvents> {}

export class MediaOutputController extends EventEmitter<MediaOutputController> {
    private readonly renderer: MediaRenderer;
    private readonly rendererListeners: ReturnType<MediaRenderer["on"]>;
    private closing?: Promise<void>;
    private closed = false;

    private constructor(renderer: MediaRenderer) {
        super();

        this.renderer = renderer;
        this.rendererListeners = this.renderer.on({
            error: (error) => {
                this.emit("error", error);
            },
            audiostatechange: (enabled) => {
                this.emit("audiostatechange", enabled);
            },
            enhancementstatechange: (state) => {
                this.emit("enhancementstatechange", state);
            },
        });
    }

    /**
     * Creates the canvas renderer for the current browser environment.
     */
    public static async create(
        provideOutput: CanvasOutputProvider,
        frameProcessor?: FrameTextureProcessor,
        asyncFrameProcessors: readonly AsyncFrameTextureProcessor[] = [],
    ): Promise<MediaOutputController> {
        return new MediaOutputController(
            await MediaRenderer.create(
                provideOutput,
                frameProcessor,
                asyncFrameProcessors,
            ),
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
     * Returns the current state of optional asynchronous video enhancement.
     */
    public get videoEnhancementState(): VideoEnhancementState {
        return this.renderer.videoEnhancementState;
    }

    /**
     * Enables or bypasses asynchronous video enhancement on future frames.
     */
    public setVideoEnhancementEnabled(enabled: boolean): Promise<void> {
        return this.renderer.setVideoEnhancementEnabled(enabled);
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
     * Returns visible video geometry used to normalize absolute pointer input
     * and scale relative movement.
     */
    public inputGeometry(element: HTMLElement): InputGeometry {
        return this.renderer.inputGeometry(element);
    }

    /**
     * Releases media resources while leaving the application canvas mounted.
     */
    public close(): Promise<void> {
        if (this.closing) {
            return this.closing;
        }

        if (this.closed) {
            return Promise.resolve();
        }

        this.closed = true;
        this.rendererListeners.dispose();
        this.closing = this.renderer.close();

        return this.closing;
    }
}
