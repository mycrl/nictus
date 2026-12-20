import { type AsyncFrameTextureProcessor, VideoEnhancementUnavailableError } from "../render";
import { loadShader, onnxLumaShaderUrl, onnxResidualShaderUrl } from "../shaders";
import { type OnnxModelBytes, OnnxVideoRuntime } from "./runtime";

const GPU_BUFFER_USAGE_COPY_DST = 0x0008;
const GPU_BUFFER_USAGE_UNIFORM = 0x0040;
const GPU_TEXTURE_USAGE_TEXTURE_BINDING = 0x0004;
const GPU_TEXTURE_USAGE_RENDER_ATTACHMENT = 0x0010;

/**
 * Loads ONNX model bytes when video enhancement is first enabled.
 *
 * The callback is invoked lazily and may fetch the model from application
 * storage or return bytes that are already in memory. Returning a rejected
 * promise or invalid model follows the normal enhancement error path and
 * leaves the original video stream active.
 */
export type VideoEnhancerModelLoader = () =>
    | ArrayBuffer
    | Uint8Array
    | Promise<ArrayBuffer | Uint8Array>;

/**
 * Application-owned source for the ONNX enhancement model.
 *
 * A URL or path is fetched only when enhancement is enabled. A loader may be
 * used instead when the model is bundled, authenticated, or otherwise managed
 * by the application.
 */
export type VideoEnhancerModelSource = string | URL | VideoEnhancerModelLoader;

/**
 * GPU video enhancement stage for one media session.
 *
 * The stage packs normalized luminance from the renderer texture, asks the
 * ONNX runtime for one residual, and fuses that residual back into an RGBA
 * texture.
 *
 * The model contract is one fixed-shape FP16 luminance input and one
 * same-shape FP16 luminance residual output. Model loading and ONNX Runtime
 * initialization happen lazily on the first enable operation. Subsequent
 * disable and enable operations reuse the initialized GPU resources.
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
     * Creates one enhancer backed by the supplied model or lazy model loader.
     *
     * Omitting the source keeps enhancement unavailable without affecting
     * normal video rendering.
     */
    public constructor(private readonly modelSource?: VideoEnhancerModelSource) {}

    /**
     * Prepares the ONNX runtime and the two GPU processing pipelines.
     */
    public async initialize(device: GPUDevice): Promise<void> {
        if (this.device) {
            throw new Error("the video enhancer is already initialized");
        }

        console.info("[Nictus enhancement] initializing video enhancer", {
            shaderF16: device.features.has("shader-f16"),
        });
        this.device = device;

        try {
            const model = await this.loadModel();
            if (!model) {
                throw new VideoEnhancementUnavailableError(
                    "the video enhancement model is not configured",
                );
            }

            console.info("[Nictus enhancement] model bytes loaded", {
                bytes: model.byteLength,
            });
            await this.runtime.initialize(device, model);

            this.width = this.runtime.width;
            this.height = this.runtime.height;

            await this.createResources(device);
            console.info("[Nictus enhancement] GPU enhancement pipeline ready", {
                width: this.width,
                height: this.height,
            });
        } catch (error) {
            console.error("[Nictus enhancement] video enhancer initialization failed", error);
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
            console.error("[Nictus enhancement] source size does not match the model", {
                expected: [this.width, this.height],
                received: [source.width, source.height],
            });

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
        if (this.device) {
            console.info("[Nictus enhancement] disposing video enhancer");
        }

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
     * Resolves the configured model source to bytes consumed by ONNX Runtime.
     */
    private async loadModel(): Promise<OnnxModelBytes | undefined> {
        const source = this.modelSource;
        if (!source) {
            return undefined;
        }

        console.info("[Nictus enhancement] resolving model source", {
            kind: typeof source === "function" ? "loader" : source instanceof URL ? "URL" : source,
        });

        const model = typeof source === "function" ? await source() : source;
        if (typeof model !== "string" && !(model instanceof URL)) {
            return model;
        }

        console.info("[Nictus enhancement] fetching model", { url: String(model) });
        const response = await fetch(model);
        if (!response.ok) {
            console.error("[Nictus enhancement] model request failed", {
                url: String(model),
                status: response.status,
                statusText: response.statusText,
            });

            throw new Error(
                `failed to load the video enhancement model: HTTP ${response.status} ${response.statusText}`,
            );
        }

        console.info("[Nictus enhancement] model response received", {
            url: String(model),
            status: response.status,
            contentLength: response.headers.get("content-length"),
        });

        return response.arrayBuffer();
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
