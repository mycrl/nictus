/**
 * Video backend selected by the SDK for one media session.
 */
export type VideoOutputKind = "webgpu" | "video";

/**
 * Presentation strategy requested when a media session is created.
 *
 * `auto` probes WebGPU first and falls back to native video playback when the
 * WebGPU stack is unavailable. `webgpu` and `video` force one presentation
 * path so applications can make the choice explicit before connecting.
 */
export type RenderBackend = "auto" | VideoOutputKind;

/**
 * Element returned for the backend requested by the SDK.
 */
export type VideoOutputElement = HTMLCanvasElement | HTMLVideoElement;

/**
 * Supplies the DOM element required by the selected video backend.
 *
 * The SDK calls this provider only for the backend requested by the session
 * configuration. With `auto`, it probes WebGPU before requesting a canvas and
 * requests a video element only when that probe cannot initialize.
 * The application owns the returned element, including mounting and removing
 * it from the document. A WebGPU request must return a canvas that has not
 * already been claimed by another rendering context. A video request must
 * return a video element whose `srcObject` the SDK may replace.
 *
 * ```ts
 * const output: VideoOutputProvider = async (kind) => {
 *     if (kind === "webgpu") {
 *         const canvas = document.createElement("canvas");
 *         host.append(canvas);
 *
 *         return canvas;
 *     }
 *
 *     const video = document.createElement("video");
 *     video.autoplay = true;
 *     video.muted = true;
 *     host.append(video);
 *
 *     return video;
 * };
 * ```
 */
export type VideoOutputProvider = (
    kind: VideoOutputKind,
) => VideoOutputElement | Promise<VideoOutputElement>;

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
 * Selected video output and the DOM element owned by the application.
 */
export type MediaSessionOutput =
    | {
          /**
           * WebGPU canvas presentation.
           */
          readonly kind: "webgpu";
          /**
           * Canvas configured by the SDK.
           */
          readonly element: HTMLCanvasElement;
      }
    | {
          /**
           * Native video fallback presentation.
           */
          readonly kind: "video";
          /**
           * Video element bound to the inbound media stream by the SDK.
           */
          readonly element: HTMLVideoElement;
      };
