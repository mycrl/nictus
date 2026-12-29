export { MediaOutput } from "./output";

/**
 * Supplies the canvas owned by the application for one media session.
 *
 * The SDK probes WebGPU before calling the provider. It requires a canvas that
 * has not already been claimed by another rendering context and configures it
 * for WebGPU presentation. The application owns the canvas, including mounting
 * and removing it from the document.
 *
 * ```ts
 * const output: CanvasOutputProvider = async () => {
 *     const canvas = document.createElement("canvas");
 *     host.append(canvas);
 *
 *     return canvas;
 * };
 * ```
 */
export type CanvasOutputProvider = () => HTMLCanvasElement | Promise<HTMLCanvasElement>;

/**
 * Optional GPU work applied to each decoded video frame before presentation.
 *
 * The SDK creates the WebGPU device and calls {@link initialize} once. Each
 * frame then calls {@link process} with a GPU texture copied directly from the
 * decoded VideoFrame. The SDK supplies its command encoder so processors can
 * record work into the same GPU submission as frame upload and presentation.
 *
 * The returned texture is borrowed by the SDK for final presentation. The
 * processor retains ownership and releases it through {@link dispose}.
 * Use one processor instance per session; do not share mutable pipelines or
 * textures across concurrently initialized devices.
 *
 * ```ts
 * class MyProcessor implements FrameTextureProcessor {
 *     private device?: GPUDevice;
 *
 *     public initialize(device: GPUDevice): void {
 *         this.device = device;
 *     }
 *
 *     public process(source: GPUTexture, encoder?: GPUCommandEncoder): GPUTexture {
 *         // Record custom GPU work into `encoder` and return a sampleable texture.
 *     }
 * }
 * ```
 */
export interface FrameTextureProcessor {
    /**
     * Stores the SDK device and creates processor-owned GPU resources.
     */
    initialize(device: GPUDevice): void | Promise<void>;

    /**
     * Processes one decoded frame texture and returns its presentation texture.
     *
     * The returned texture must be sampleable by the SDK device. The SDK does
     * not destroy it; the processor may reuse it for later frames.
     *
     * Processors should record commands into the supplied encoder whenever
     * possible. When the encoder is omitted, a processor may submit its own
     * command buffer.
     */
    process(source: GPUTexture, encoder?: GPUCommandEncoder): GPUTexture;

    /**
     * Releases processor-owned pipelines and textures when the session closes.
     */
    dispose?(): void | Promise<void>;
}

/**
 * Optional asynchronous texture processor applied after a decoded frame
 * reaches a reusable WebGPU texture and before it is presented on the canvas.
 *
 * Unlike {@link FrameTextureProcessor}, an asynchronous processor owns its
 * command submissions. This lets an independent GPU backend run without
 * forcing the renderer to wait synchronously inside one command encoder. A
 * renderer may be configured with an ordered list of processors.
 * It passes the first source texture to the first processor, passes each
 * returned texture to the next processor, and presents only the final texture.
 *
 * Processors are invoked strictly in order. All commands needed to produce a
 * returned texture must be submitted to the renderer's queue before the
 * promise resolves. The next processor and the final presentation are then
 * submitted on that same queue, so its work follows the previous processor
 * without requiring shared command encoders.
 *
 * The renderer keeps at most one complete chain in flight and drops decoded
 * frames while it runs. A source texture remains valid and unchanged until
 * the processor's promise settles. A returned texture must belong to the
 * processor, use the SDK device, and remain valid until this frame finishes
 * presentation. The renderer never destroys a processor-owned texture.
 *
 * ```ts
 * class ExampleEnhancer implements AsyncFrameTextureProcessor {
 *     private device?: GPUDevice;
 *     private output?: GPUTexture;
 *
 *     public initialize(device: GPUDevice): void {
 *         this.device = device;
 *         this.output = device.createTexture({
 *             size: [1920, 1080],
 *             format: "rgba8unorm",
 *             usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.TEXTURE_BINDING,
 *         });
 *     }
 *
 *     public async process(source: GPUTexture): Promise<GPUTexture> {
 *         const output = this.output;
 *         if (!output) {
 *             throw new Error("enhancer is not initialized");
 *         }
 *
 *         // Submit commands that transform `source` into `output`.
 *         return output;
 *     }
 *
 *     public dispose(): void {
 *         this.output?.destroy();
 *     }
 * }
 * ```
 */
export interface AsyncFrameTextureProcessor {
    /**
     * Stores the SDK device and creates processor-owned resources.
     *
     * Initialization runs lazily in chain order when asynchronous processing
     * is first enabled. Rejecting leaves the original renderer active.
     */
    initialize(device: GPUDevice): void | Promise<void>;

    /**
     * Processes one source texture and returns the texture consumed by the
     * next processor or, for the final processor, presentation.
     *
     * While this promise is pending new video frames are dropped instead of
     * queued. The next processor is called only after this promise resolves.
     * A rejection disables the chain and resumes the original path without
     * closing the session.
     */
    process(source: GPUTexture): GPUTexture | Promise<GPUTexture>;

    /**
     * Releases processor-owned GPU resources when the session closes.
     *
     * Release must remain safe even when initialization did not complete.
     */
    dispose?(): void | Promise<void>;
}

/**
 * Lifecycle of the optional asynchronous video enhancement stage.
 */
export type VideoEnhancementState =
    | "disabled"
    | "initializing"
    | "enabled"
    | "unavailable"
    | "error";

/**
 * Indicates that an optional video enhancement stage has no usable backend.
 *
 * The renderer maps this expected condition to the `unavailable` state. Other
 * initialization and processing failures use `error`.
 */
export class VideoEnhancementUnavailableError extends Error {
    public readonly name = "VideoEnhancementUnavailableError";

    public constructor(message = "video enhancement is unavailable", options?: ErrorOptions) {
        super(message, options);
    }
}

/**
 * Canvas configured by the SDK for one media session.
 */
export interface MediaSessionOutput {
    /**
     * Application-owned canvas configured for WebGPU presentation.
     */
    readonly element: HTMLCanvasElement;
}

/**
 * Video geometry exposed by the output service for pointer mapping.
 */
export interface ViewportGeometry {
    /**
     * Visible video rectangle in client coordinates, excluding letterboxing.
     */
    area: DOMRect;
    /**
     * Horizontal decoded-pixels-per-CSS-pixel ratio.
     */
    scaleX: number;
    /**
     * Vertical decoded-pixels-per-CSS-pixel ratio.
     */
    scaleY: number;
}
