import type { AsyncFrameTextureProcessor } from "../render";
import { Logger } from "../logging";
import { enhancementShaderUrl, loadShader } from "../shaders";

const GPU_BUFFER_USAGE_COPY_DST = 0x0008;
const GPU_BUFFER_USAGE_UNIFORM = 0x0040;
const GPU_TEXTURE_USAGE_TEXTURE_BINDING = 0x0004;
const GPU_TEXTURE_USAGE_RENDER_ATTACHMENT = 0x0010;
const PARAMETER_BUFFER_BYTES = 32;

/**
 * Tuning values for the built-in shader-based video enhancer.
 *
 * The defaults are intentionally conservative for compressed game video:
 * sharpen visible edges, ignore low-level codec noise, and add a small amount
 * of color without saturating already vivid pixels.
 */
export interface VideoEnhancerOptions {
    /**
     * Strength of luminance sharpening in `[0, 1]`. The default is `0.35`.
     *
     * Higher values increase local contrast, but also make blocking and
     * ringing in a heavily compressed source more visible.
     */
    sharpness?: number;
    /**
     * Luminance difference ignored as noise in `[0, 0.25]`.
     *
     * Values are normalized display components, so `0.015` is about four
     * levels in an 8-bit frame. The default is `0.015`.
     */
    noiseThreshold?: number;
    /**
     * Uniform color saturation multiplier in `[0, 2]`. The default is `1.05`.
     * A value of `1` leaves saturation unchanged.
     */
    saturation?: number;
    /**
     * Extra saturation in `[0, 1]` applied more strongly to muted colors.
     *
     * Unlike a uniform saturation multiplier, vibrance leaves already vivid
     * colors nearly unchanged and therefore clips them less often. The
     * default is `0.12`.
     */
    vibrance?: number;
}

/**
 * Built-in shader-based enhancement for one media session.
 *
 * The processor runs one full-resolution render pass on the renderer device.
 * It reconstructs a 3x3 Gaussian blur from four bilinear samples, sharpens
 * only luminance, and applies a luminance-preserving saturation/vibrance
 * adjustment. The output is a reusable `rgba8unorm` texture consumed by the
 * renderer's normal presentation pass.
 *
 * This processor implements {@link AsyncFrameTextureProcessor} so it can be
 * included in the dynamically enabled processor chain together with external
 * async processors. It does not perform CPU work, GPU readback, or an
 * intermediate submission wait. Its render commands are submitted before
 * `process` returns, which preserves queue ordering with the next processor
 * and final presentation.
 *
 * ```ts
 * const enhancer = new VideoEnhancer({
 *     sharpness: 0.4,
 *     noiseThreshold: 0.012,
 *     saturation: 1.04,
 *     vibrance: 0.1,
 * });
 *
 * const config = new MediaSessionConfig({
 *     output: provideCanvas,
 *     asyncFrameProcessors: [enhancer],
 * });
 *
 * // Initialization and shader loading are deferred until this call.
 * await session.media.setVideoEnhancementEnabled(true);
 * ```
 */
export class VideoEnhancer implements AsyncFrameTextureProcessor {
    private device?: GPUDevice;
    private pipeline?: GPURenderPipeline;
    private sampler?: GPUSampler;
    private parameters?: GPUBuffer;
    private outputTexture?: GPUTexture;
    private outputWidth = 0;
    private outputHeight = 0;
    private boundSource?: GPUTexture;
    private bindGroup?: GPUBindGroup;
    private parameterWidth = 0;
    private parameterHeight = 0;
    private readonly sharpness: number;
    private readonly noiseThreshold: number;
    private readonly saturation: number;
    private readonly vibrance: number;

    /**
     * Creates an enhancer that uses the supplied tuning values.
     *
     * Numeric options are clamped to their documented ranges. Invalid values
     * such as `NaN` fall back to the corresponding default.
     */
    public constructor(options: VideoEnhancerOptions = {}) {
        this.sharpness = VideoEnhancer.clampOption(options.sharpness, 0.35, 0, 1);
        this.noiseThreshold = VideoEnhancer.clampOption(options.noiseThreshold, 0.015, 0, 0.25);
        this.saturation = VideoEnhancer.clampOption(options.saturation, 1.05, 0, 2);
        this.vibrance = VideoEnhancer.clampOption(options.vibrance, 0.12, 0, 1);
    }

    /**
     * Loads the WGSL asset and creates the reusable enhancement pipeline.
     */
    public async initialize(device: GPUDevice): Promise<void> {
        if (this.device) {
            throw new Error("the video enhancer is already initialized");
        }

        const shader = await loadShader(enhancementShaderUrl);
        device.pushErrorScope("validation");

        let scopeOpen = true;
        let parameters: GPUBuffer | undefined;
        try {
            const module = device.createShaderModule({
                label: "nictus-video-enhancement",
                code: shader,
            });

            const pipeline = await device.createRenderPipelineAsync({
                label: "nictus-video-enhancement",
                layout: "auto",
                vertex: {
                    module,
                    entryPoint: "vertex_main",
                },
                fragment: {
                    module,
                    entryPoint: "fragment_main",
                    targets: [{ format: "rgba8unorm" }],
                },
                primitive: {
                    topology: "triangle-list",
                },
            });

            const sampler = device.createSampler({
                label: "nictus-video-enhancement",
                magFilter: "linear",
                minFilter: "linear",
                addressModeU: "clamp-to-edge",
                addressModeV: "clamp-to-edge",
            });

            parameters = device.createBuffer({
                label: "nictus-video-enhancement-parameters",
                size: PARAMETER_BUFFER_BYTES,
                usage: GPU_BUFFER_USAGE_UNIFORM | GPU_BUFFER_USAGE_COPY_DST,
            });

            const error = await device.popErrorScope();
            scopeOpen = false;
            if (error) {
                throw new Error(`WebGPU video enhancement setup failed: ${error.message}`);
            }

            this.device = device;
            this.pipeline = pipeline;
            this.sampler = sampler;
            this.parameters = parameters;

            Logger.info("enhancement", "WebGPU shader pipeline ready", {
                sharpness: this.sharpness,
                noiseThreshold: this.noiseThreshold,
                saturation: this.saturation,
                vibrance: this.vibrance,
            });
        } catch (error) {
            parameters?.destroy();
            if (scopeOpen) {
                await device.popErrorScope().catch(() => null);
            }

            throw error;
        }
    }

    /**
     * Runs one enhancement pass and returns its reusable output texture.
     *
     * Commands are submitted before this method returns, so the renderer can
     * immediately enqueue another processor or presentation on the same queue.
     */
    public process(source: GPUTexture): GPUTexture {
        const device = this.device;
        const pipeline = this.pipeline;
        const sampler = this.sampler;
        const parameters = this.parameters;
        if (!device || !pipeline || !sampler || !parameters) {
            throw new Error("the video enhancer is not initialized");
        }

        if (
            !this.outputTexture ||
            this.outputWidth !== source.width ||
            this.outputHeight !== source.height
        ) {
            this.outputTexture?.destroy();
            this.outputTexture = device.createTexture({
                label: "nictus-video-enhancement-output",
                size: [source.width, source.height],
                format: "rgba8unorm",
                usage: GPU_TEXTURE_USAGE_RENDER_ATTACHMENT | GPU_TEXTURE_USAGE_TEXTURE_BINDING,
            });

            this.outputWidth = source.width;
            this.outputHeight = source.height;
        }

        if (this.boundSource !== source || !this.bindGroup) {
            this.bindGroup = device.createBindGroup({
                label: "nictus-video-enhancement",
                layout: pipeline.getBindGroupLayout(0),
                entries: [
                    {
                        binding: 0,
                        resource: sampler,
                    },
                    {
                        binding: 1,
                        resource: source.createView(),
                    },
                    {
                        binding: 2,
                        resource: {
                            buffer: parameters,
                        },
                    },
                ],
            });

            this.boundSource = source;
        }

        if (this.parameterWidth !== source.width || this.parameterHeight !== source.height) {
            const values = new Float32Array([
                1 / source.width,
                1 / source.height,
                this.sharpness,
                this.noiseThreshold,
                this.saturation,
                this.vibrance,
                0,
                0,
            ]);

            device.queue.writeBuffer(parameters, 0, values);

            this.parameterWidth = source.width;
            this.parameterHeight = source.height;
        }

        const output = this.outputTexture;
        const encoder = device.createCommandEncoder({
            label: "nictus-video-enhancement",
        });

        const pass = encoder.beginRenderPass({
            label: "nictus-video-enhancement",
            colorAttachments: [
                {
                    view: output.createView(),
                    clearValue: { r: 0, g: 0, b: 0, a: 1 },
                    loadOp: "clear",
                    storeOp: "store",
                },
            ],
        });

        pass.setPipeline(pipeline);
        pass.setBindGroup(0, this.bindGroup);
        pass.draw(3);
        pass.end();

        device.queue.submit([encoder.finish()]);

        return output;
    }

    /**
     * Releases the reusable texture, uniform buffer, and pipeline references.
     */
    public dispose(): void {
        if (this.device) {
            Logger.debug("enhancement", "disposing video enhancer");
        }

        this.outputTexture?.destroy();
        this.parameters?.destroy();
        this.outputTexture = undefined;
        this.parameters = undefined;
        this.pipeline = undefined;
        this.sampler = undefined;
        this.bindGroup = undefined;
        this.boundSource = undefined;
        this.device = undefined;
        this.outputWidth = 0;
        this.outputHeight = 0;
        this.parameterWidth = 0;
        this.parameterHeight = 0;
    }

    private static clampOption(
        value: number | undefined,
        fallback: number,
        minimum: number,
        maximum: number,
    ): number {
        if (value === undefined || !Number.isFinite(value)) {
            return fallback;
        }

        return Math.min(maximum, Math.max(minimum, value));
    }
}
