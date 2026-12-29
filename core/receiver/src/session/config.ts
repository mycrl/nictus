import type { StreamingInputOptions } from "../input/session";
import type {
    AsyncFrameTextureProcessor,
    CanvasOutputProvider,
    FrameTextureProcessor,
} from "../output";
import type { WebRtcSessionConfig } from "../rtc";

/**
 * Values accepted when creating one browser media session.
 */
export interface MediaSessionConfigOptions {
    /**
     * Supplies the canvas configured for WebGPU presentation.
     *
     * The SDK calls the provider after probing WebGPU and validates that the
     * returned value is an HTML canvas element.
     */
    output: CanvasOutputProvider;
    /**
     * Optional application WebGPU work inserted between decoding and final
     * presentation.
     */
    frameProcessor?: FrameTextureProcessor;
    /**
     * Ordered asynchronous GPU processors. The output of each processor is
     * passed to the next one before the final texture is presented.
     *
     * This list cannot be combined with the synchronous `frameProcessor`.
     */
    asyncFrameProcessors?: readonly AsyncFrameTextureProcessor[];
    /**
     * Whether to negotiate inbound audio.
     */
    audioEnabled?: boolean;
    /**
     * Number of ICE candidates gathered before a local description is set.
     */
    iceCandidatePoolSize?: number;
    /**
     * Additional peer-connection options.
     */
    rtcConfiguration?: WebRtcSessionConfig["rtcConfiguration"];
    /**
     * Adaptive inbound jitter-buffer configuration.
     */
    adaptiveJitterBuffer?: WebRtcSessionConfig["adaptiveJitterBuffer"];
    /**
     * Keyboard and pointer behavior applied when input capture starts.
     */
    input?: StreamingInputOptions;
    /**
     * Element that receives browser input independently of the render output.
     *
     * Applications may supply a wrapper or any other layout element. Absolute
     * pointer coordinates still map to the visible video content. When omitted,
     * input remains detached until {@link MediaSessionMedia.attachInput} is
     * called.
     */
    inputElement?: HTMLElement;
}

/**
 * Configuration for one browser media session.
 *
 * ```ts
 * const config = new MediaSessionConfig({
 *     output: async () => {
 *         const canvas = document.createElement("canvas");
 *         host.append(canvas);
 *
 *         return canvas;
 *     },
 *     inputElement: document.querySelector("#input-layer") ?? undefined,
 * });
 * ```
 */
export class MediaSessionConfig implements WebRtcSessionConfig {
    /**
     * Supplies the canvas configured for WebGPU presentation.
     */
    public readonly output: CanvasOutputProvider;
    /**
     * Optional application WebGPU processing inserted before final presentation.
     */
    public readonly frameProcessor?: FrameTextureProcessor;
    /**
     * Ordered asynchronous GPU processors controlled through the session.
     */
    public readonly asyncFrameProcessors: readonly AsyncFrameTextureProcessor[];
    /**
     * Whether to negotiate inbound audio.
     */
    public audioEnabled: boolean;
    /**
     * Number of ICE candidates gathered before a local description is set.
     */
    public iceCandidatePoolSize: number;
    /**
     * Additional peer-connection options.
     */
    public rtcConfiguration?: WebRtcSessionConfig["rtcConfiguration"];
    /**
     * Adaptive inbound jitter-buffer configuration.
     */
    public adaptiveJitterBuffer?: WebRtcSessionConfig["adaptiveJitterBuffer"];
    /**
     * Keyboard and pointer behavior applied when input capture starts.
     */
    public input?: StreamingInputOptions;
    /**
     * Optional layout element used for keyboard and pointer capture.
     */
    public inputElement?: HTMLElement;

    /**
     * Creates a configuration with browser streaming defaults.
     */
    public constructor(options: MediaSessionConfigOptions) {
        this.output = options.output;
        this.frameProcessor = options.frameProcessor;
        this.asyncFrameProcessors = [...(options.asyncFrameProcessors ?? [])];
        this.audioEnabled = options.audioEnabled ?? false;
        this.iceCandidatePoolSize = options.iceCandidatePoolSize ?? 4;
        this.rtcConfiguration = options.rtcConfiguration;
        this.adaptiveJitterBuffer = options.adaptiveJitterBuffer;
        this.input = options.input;
        this.inputElement = options.inputElement;
    }
}
