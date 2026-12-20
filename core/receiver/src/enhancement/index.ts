import { type AsyncFrameTextureProcessor, VideoEnhancementUnavailableError } from "../render";
import { loadShader, onnxLumaShaderUrl, onnxResidualShaderUrl } from "../shaders";
import { type OnnxModelBytes, OnnxVideoRuntime } from "./runtime";

const GPU_BUFFER_USAGE_COPY_DST = 0x0008;
const GPU_BUFFER_USAGE_UNIFORM = 0x0040;
const GPU_TEXTURE_USAGE_TEXTURE_BINDING = 0x0004;
const GPU_TEXTURE_USAGE_RENDER_ATTACHMENT = 0x0010;

/**
 * GPU video enhancement stage for one media session.
 *
 * The stage packs normalized luminance from the renderer texture, asks the
 * ONNX runtime for one residual, and fuses that residual back into an RGBA
 * texture. Model acquisition is the only intentionally empty integration
 * point; the runtime and GPU processing path are otherwise connected.
 *
 * The model contract is one fixed-shape FP16 luminance input and one
 * same-shape FP16 luminance residual output. See `loadModel` for where trained
 * model bytes enter the pipeline.
 */
export class VideoEnhancer implements AsyncFrameTextureProcessor {
    private device?: GPUDevice;
    private readonly runtime = new OnnxVideoRuntime();
    private width = 0;
    private height = 0;
    private packUniform?: GPUBuffer;
    private postUniform?: GPUBuffer;
    private packPipeline?: GPUComputePipeline;
    private postPipeline?: GPURenderPipeline;
    private packBindGroup?: GPUBindGroup;
    private packSource?: GPUTexture;
    private outputTexture?: GPUTexture;
    private pendingOutputWork?: Promise<void>;

    /**
     * Prepares the ONNX runtime and the two GPU processing pipelines.
     */
    public async initialize(device: GPUDevice): Promise<void> {
        if (this.device) {
            throw new Error("the video enhancer is already initialized");
        }

        this.device = device;

        try {
            const model = await this.loadModel(device);
            if (!model) {
                throw new VideoEnhancementUnavailableError(
                    "the video enhancement model is not configured",
                );
            }

            await this.runtime.initialize(device, model);
            this.width = this.runtime.width;
            this.height = this.runtime.height;
            await this.createResources(device);
        } catch (error) {
            await this.dispose();

            throw error;
        }
    }

    /**
     * Packs one frame, runs the ONNX graph on the same GPU device, and writes
     * its luminance residual back into a reusable RGBA texture.
     */
    public async process(source: GPUTexture): Promise<GPUTexture> {
        const device = this.device;
        const inputBuffer = this.runtime.inputBuffer;
        if (
            !device ||
            !inputBuffer ||
            !this.packPipeline ||
            !this.postPipeline ||
            !this.packUniform ||
            !this.postUniform ||
            !this.outputTexture
        ) {
            throw new Error("the video enhancer is not initialized");
        }

        if (source.width !== this.width || source.height !== this.height) {
            throw new RangeError(
                `the enhancement model expects ${this.width}x${this.height}, received ${source.width}x${source.height}`,
            );
        }

        await this.releasePendingOutput();

        if (this.packSource !== source || !this.packBindGroup) {
            this.packBindGroup = device.createBindGroup({
                label: "nictus-enhancement-pack",
                layout: this.packPipeline.getBindGroupLayout(0),
                entries: [
                    {
                        binding: 0,
                        resource: source.createView(),
                    },
                    {
                        binding: 1,
                        resource: {
                            buffer: inputBuffer,
                        },
                    },
                    {
                        binding: 2,
                        resource: {
                            buffer: this.packUniform,
                        },
                    },
                ],
            });
            this.packSource = source;
        }

        const pixelCount = this.width * this.height;
        const wordCount = Math.ceil(pixelCount / 2);
        const packEncoder = device.createCommandEncoder({
            label: "nictus-enhancement-pack",
        });
        const packPass = packEncoder.beginComputePass({
            label: "nictus-enhancement-pack",
        });
        packPass.setPipeline(this.packPipeline);
        packPass.setBindGroup(0, this.packBindGroup);
        packPass.dispatchWorkgroups(Math.ceil(wordCount / 256));
        packPass.end();
        device.queue.submit([packEncoder.finish()]);

        const residualBuffer = await this.runtime.run();
        try {
            const bindGroup = device.createBindGroup({
                label: "nictus-enhancement-residual",
                layout: this.postPipeline.getBindGroupLayout(0),
                entries: [
                    {
                        binding: 0,
                        resource: source.createView(),
                    },
                    {
                        binding: 1,
                        resource: {
                            buffer: residualBuffer,
                        },
                    },
                    {
                        binding: 2,
                        resource: {
                            buffer: this.postUniform,
                        },
                    },
                ],
            });
            const encoder = device.createCommandEncoder({
                label: "nictus-enhancement-residual",
            });
            const pass = encoder.beginRenderPass({
                label: "nictus-enhancement-residual",
                colorAttachments: [
                    {
                        view: this.outputTexture.createView(),
                        clearValue: { r: 0, g: 0, b: 0, a: 1 },
                        loadOp: "clear",
                        storeOp: "store",
                    },
                ],
            });
            pass.setPipeline(this.postPipeline);
            pass.setBindGroup(0, bindGroup);
            pass.draw(3);
            pass.end();
            device.queue.submit([encoder.finish()]);
        } catch (error) {
            this.runtime.releaseOutput();

            throw error;
        }

        this.pendingOutputWork = device.queue.onSubmittedWorkDone();

        return this.outputTexture;
    }

    /**
     * Waits for residual work and releases all enhancer-owned resources.
     */
    public async dispose(): Promise<void> {
        try {
            try {
                await this.releasePendingOutput();
            } finally {
                await this.runtime.dispose();
            }
        } finally {
            this.packUniform?.destroy();
            this.postUniform?.destroy();
            this.outputTexture?.destroy();
            this.packUniform = undefined;
            this.postUniform = undefined;
            this.outputTexture = undefined;
            this.packPipeline = undefined;
            this.postPipeline = undefined;
            this.packBindGroup = undefined;
            this.packSource = undefined;
            this.width = 0;
            this.height = 0;
            this.device = undefined;
        }
    }

    /**
     * Supplies the trained ONNX model bytes.
     *
     * Model acquisition and export validation are intentionally left to the
     * training task. Returning bytes from this method activates the rest of
     * the GPU inference path.
     */
    protected async loadModel(_device: GPUDevice): Promise<OnnxModelBytes | undefined> {
        return undefined;
    }

    private async createResources(device: GPUDevice): Promise<void> {
        const [lumaShader, residualShader] = await Promise.all([
            loadShader(onnxLumaShaderUrl),
            loadShader(onnxResidualShaderUrl),
        ]);

        device.pushErrorScope("validation");
        let scopeOpen = true;

        try {
            const pixelCount = this.width * this.height;
            const packUniform = device.createBuffer({
                label: "nictus-enhancement-pack-parameters",
                size: 16,
                usage: GPU_BUFFER_USAGE_UNIFORM | GPU_BUFFER_USAGE_COPY_DST,
            });
            const postUniform = device.createBuffer({
                label: "nictus-enhancement-post-parameters",
                size: 16,
                usage: GPU_BUFFER_USAGE_UNIFORM | GPU_BUFFER_USAGE_COPY_DST,
            });

            device.queue.writeBuffer(
                packUniform,
                0,
                new Uint32Array([this.width, this.height, pixelCount, 0]),
            );

            const postParameters = new ArrayBuffer(16);
            const postView = new DataView(postParameters);
            postView.setUint32(0, this.width, true);
            postView.setUint32(4, this.height, true);
            postView.setUint32(8, pixelCount, true);
            postView.setFloat32(12, 1, true);
            device.queue.writeBuffer(postUniform, 0, postParameters);

            this.packUniform = packUniform;
            this.postUniform = postUniform;

            const packModule = device.createShaderModule({
                label: "nictus-enhancement-luma",
                code: lumaShader,
            });
            const residualModule = device.createShaderModule({
                label: "nictus-enhancement-residual",
                code: residualShader,
            });
            this.packPipeline = await device.createComputePipelineAsync({
                label: "nictus-enhancement-luma",
                layout: "auto",
                compute: {
                    module: packModule,
                    entryPoint: "pack_luma",
                },
            });
            this.postPipeline = await device.createRenderPipelineAsync({
                label: "nictus-enhancement-residual",
                layout: "auto",
                vertex: {
                    module: residualModule,
                    entryPoint: "vertex_main",
                },
                fragment: {
                    module: residualModule,
                    entryPoint: "fragment_main",
                    targets: [{ format: "rgba8unorm" }],
                },
                primitive: {
                    topology: "triangle-list",
                },
            });
            this.outputTexture = device.createTexture({
                label: "nictus-enhancement-output",
                size: [this.width, this.height],
                format: "rgba8unorm",
                usage: GPU_TEXTURE_USAGE_RENDER_ATTACHMENT | GPU_TEXTURE_USAGE_TEXTURE_BINDING,
            });

            const error = await device.popErrorScope();
            scopeOpen = false;
            if (error) {
                throw new Error(`WebGPU video enhancement setup failed: ${error.message}`);
            }
        } catch (error) {
            if (scopeOpen) {
                await device.popErrorScope().catch(() => null);
            }

            throw error;
        }
    }

    private async releasePendingOutput(): Promise<void> {
        if (!this.pendingOutputWork) {
            return;
        }

        try {
            await this.pendingOutputWork;
        } finally {
            this.runtime.releaseOutput();
            this.pendingOutputWork = undefined;
        }
    }
}
