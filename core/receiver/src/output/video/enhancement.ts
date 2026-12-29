import type { AsyncFrameTextureProcessor } from "../index";
import { Logger } from "../../logging";
import { enhancementShaderUrl, loadShader } from "./shaders";

const GPU_BUFFER_USAGE_COPY_DST = 0x0008;
const GPU_BUFFER_USAGE_UNIFORM = 0x0040;
const GPU_TEXTURE_USAGE_TEXTURE_BINDING = 0x0004;
const GPU_TEXTURE_USAGE_RENDER_ATTACHMENT = 0x0010;
const PARAMETER_BUFFER_BYTES = 16;

/**
 * Tuning values for the built-in FidelityFX RCAS video enhancer.
 *
 * The sharpening stage is AMD's Robust Contrast Adaptive Sharpening algorithm.
 * Saturation and vibrance remain an explicit Nictus extension after RCAS and
 * are not part of the AMD algorithm.
 */
export interface VideoEnhancerOptions {
    /**
     * FidelityFX RCAS sharpness in `[0, 1]`. The default is `0.35`.
     *
     * FidelityFX maps this value to `2 - 2 * sharpness` stops of sharpening
     * reduction. Consequently `1` selects maximum RCAS strength and `0`
     * selects the minimum supported strength rather than bypassing the pass.
     * Disable the media session's enhancement switch to bypass processing.
     */
    sharpness?: number;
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
 * The processor runs AMD FidelityFX Robust Contrast Adaptive Sharpening
 * (RCAS) in one full-resolution WGSL render pass on the renderer device. RCAS
 * uses a five-tap cross, solves for the strongest local sharpening lobe that
 * does not clip, and attenuates sharpening where high-frequency oscillation
 * looks like noise. A luminance-preserving saturation/vibrance adjustment
 * optionally follows the RCAS result.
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
    private parameters?: GPUBuffer;
    private outputTexture?: GPUTexture;
    private outputWidth = 0;
    private outputHeight = 0;
    private boundSource?: GPUTexture;
    private bindGroup?: GPUBindGroup;
    private readonly sharpness: number;
    private readonly rcasScale: number;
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
        // FidelityFX remaps its public sharpness value to RCAS stops and then
        // calls FsrRcasCon, whose constant is exp2(-stops).
        this.rcasScale = 2 ** (2 * this.sharpness - 2);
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
            this.parameters = parameters;

            device.queue.writeBuffer(
                parameters,
                0,
                new Float32Array([
                    this.rcasScale,
                    this.saturation,
                    this.vibrance,
                    0,
                ]),
            );

            Logger.info("enhancement", "WebGPU FidelityFX RCAS pipeline ready", {
                sharpness: this.sharpness,
                rcasScale: this.rcasScale,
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
        const parameters = this.parameters;
        if (!device || !pipeline || !parameters) {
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
                        resource: source.createView(),
                    },
                    {
                        binding: 1,
                        resource: {
                            buffer: parameters,
                        },
                    },
                ],
            });

            this.boundSource = source;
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
        this.bindGroup = undefined;
        this.boundSource = undefined;
        this.device = undefined;
        this.outputWidth = 0;
        this.outputHeight = 0;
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
