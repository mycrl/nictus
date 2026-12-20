export { MediaOutputController } from "./controller";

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
 * Canvas configured by the SDK for one media session.
 */
export interface MediaSessionOutput {
    /**
     * Application-owned canvas configured for WebGPU presentation.
     */
    readonly element: HTMLCanvasElement;
}
