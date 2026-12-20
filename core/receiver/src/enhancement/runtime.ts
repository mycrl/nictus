import type { InferenceSession, Tensor } from "onnxruntime-web/webgpu";

export type OnnxModelBytes = ArrayBuffer | Uint8Array;

const GPU_BUFFER_USAGE_COPY_SRC = 0x0004;
const GPU_BUFFER_USAGE_COPY_DST = 0x0008;
const GPU_BUFFER_USAGE_STORAGE = 0x0080;

/**
 * ONNX Runtime WebGPU resources for one video enhancement model.
 *
 * This class owns the Session, input Tensor, packed input buffer, and the
 * currently returned output Tensor. It knows nothing about decoded textures,
 * shaders, or residual fusion. The video enhancement pipeline writes packed
 * luminance into {@link inputBuffer}, calls {@link run}, reads the returned
 * residual buffer, and calls {@link releaseOutput} after its GPU work finishes.
 */
export class OnnxVideoRuntime {
    private device?: GPUDevice;
    private session?: InferenceSession;
    private inputName = "";
    private outputName = "";
    private modelWidth = 0;
    private modelHeight = 0;
    private packedInputBuffer?: GPUBuffer;
    private inputTensor?: Tensor;
    private pendingOutput?: Tensor;
    private inferenceLogged = false;

    /**
     * Width declared by the fixed-shape ONNX input.
     */
    public get width(): number {
        return this.modelWidth;
    }

    /**
     * Height declared by the fixed-shape ONNX input.
     */
    public get height(): number {
        return this.modelHeight;
    }

    /**
     * GPU buffer that receives packed FP16 luminance before each inference.
     */
    public get inputBuffer(): GPUBuffer | undefined {
        return this.packedInputBuffer;
    }

    /**
     * Creates the WebGPU ONNX Session and validates its fixed tensor contract.
     *
     * The output must remain a storage-readable GPU buffer so the fusion shader
     * can consume it without copying residuals through CPU memory.
     */
    public async initialize(device: GPUDevice, model: OnnxModelBytes): Promise<void> {
        if (this.device) {
            throw new Error("the ONNX video runtime is already initialized");
        }

        this.device = device;

        try {
            console.info("[Nictus enhancement] creating ONNX Runtime WebGPU session", {
                modelBytes: model.byteLength,
                shaderF16: device.features.has("shader-f16"),
            });
            const ort = await import("onnxruntime-web/webgpu");
            const session = await ort.InferenceSession.create(
                model instanceof Uint8Array ? model : new Uint8Array(model),
                {
                    executionProviders: [
                        {
                            name: "webgpu",
                            preferredLayout: "NCHW",
                            device,
                        },
                    ],
                    graphOptimizationLevel: "all",
                    preferredOutputLocation: "gpu-buffer",
                },
            );

            this.session = session;
            console.info("[Nictus enhancement] ONNX Runtime session created", {
                inputs: session.inputMetadata,
                outputs: session.outputMetadata,
            });
            const inputDims = this.configureModel(session);
            console.info("[Nictus enhancement] ONNX model contract validated", {
                inputName: this.inputName,
                outputName: this.outputName,
                inputDims,
                width: this.modelWidth,
                height: this.modelHeight,
            });

            const pixelCount = this.modelWidth * this.modelHeight;
            const wordCount = Math.ceil(pixelCount / 2);
            const inputBuffer = device.createBuffer({
                label: "nictus-enhancement-luma",
                size: wordCount * Uint32Array.BYTES_PER_ELEMENT,
                usage:
                    GPU_BUFFER_USAGE_STORAGE |
                    GPU_BUFFER_USAGE_COPY_DST |
                    GPU_BUFFER_USAGE_COPY_SRC,
            });

            this.packedInputBuffer = inputBuffer;
            this.inputTensor = ort.Tensor.fromGpuBuffer(inputBuffer, {
                dataType: "float16",
                dims: inputDims,
            });
            console.info("[Nictus enhancement] ONNX GPU input tensor ready", {
                bufferBytes: inputBuffer.size,
                dims: inputDims,
            });
        } catch (error) {
            console.error("[Nictus enhancement] ONNX Runtime initialization failed", error);
            await this.dispose();

            throw error;
        }
    }

    /**
     * Runs one inference using the currently packed input buffer.
     *
     * The returned GPU buffer remains valid until {@link releaseOutput}. Only
     * one output may be outstanding at a time so the caller cannot overwrite
     * data that its residual shader is still reading.
     */
    public async run(): Promise<GPUBuffer> {
        if (!this.device || !this.session || !this.inputTensor || !this.outputName) {
            throw new Error("the ONNX video runtime is not initialized");
        }

        if (this.pendingOutput) {
            throw new Error("the previous ONNX output must be released before another run");
        }

        let outputs: InferenceSession.ReturnType;
        try {
            outputs = await this.session.run({
                [this.inputName]: this.inputTensor,
            });
        } catch (error) {
            console.error("[Nictus enhancement] ONNX inference failed", error);

            throw new Error("the ONNX video enhancement inference failed", {
                cause: error,
            });
        }

        const output = outputs[this.outputName];
        if (!output || output.location !== "gpu-buffer") {
            console.error("[Nictus enhancement] ONNX output is not a GPU buffer", {
                outputName: this.outputName,
                location: output?.location,
            });
            output?.dispose();

            throw new Error(`the ONNX model output '${this.outputName}' is not a GPU buffer`);
        }

        if ((output.gpuBuffer.usage & GPU_BUFFER_USAGE_STORAGE) === 0) {
            console.error("[Nictus enhancement] ONNX output buffer is not storage-readable", {
                outputName: this.outputName,
                usage: output.gpuBuffer.usage,
                size: output.gpuBuffer.size,
            });
            output.dispose();

            throw new Error(
                "the ONNX model output buffer is not readable by a WebGPU storage binding",
            );
        }

        this.pendingOutput = output;

        if (!this.inferenceLogged) {
            this.inferenceLogged = true;
            console.info("[Nictus enhancement] first ONNX inference completed", {
                outputName: this.outputName,
                outputBytes: output.gpuBuffer.size,
                outputUsage: output.gpuBuffer.usage,
            });
        }

        return output.gpuBuffer;
    }

    /**
     * Releases the Tensor that owns the most recently returned GPU buffer.
     */
    public releaseOutput(): void {
        this.pendingOutput?.dispose();
        this.pendingOutput = undefined;
    }

    /**
     * Releases the ONNX Session, input Tensor, and packed input GPU buffer.
     */
    public async dispose(): Promise<void> {
        const session = this.session;

        this.releaseOutput();
        this.session = undefined;

        try {
            await session?.release();
        } finally {
            this.inputTensor?.dispose();
            this.packedInputBuffer?.destroy();
            this.inputTensor = undefined;
            this.packedInputBuffer = undefined;
            this.inputName = "";
            this.outputName = "";
            this.modelWidth = 0;
            this.modelHeight = 0;
            this.device = undefined;
            this.inferenceLogged = false;
        }
    }

    private configureModel(session: InferenceSession): readonly number[] {
        if (session.inputMetadata.length !== 1 || session.outputMetadata.length !== 1) {
            throw new Error("the ONNX enhancement model must have one input and one output");
        }

        const input = session.inputMetadata[0];
        const output = session.outputMetadata[0];
        if (!input.isTensor || !output.isTensor) {
            throw new Error("the ONNX enhancement input and output must be tensors");
        }

        if (input.type !== "float16" || output.type !== "float16") {
            throw new Error("the ONNX enhancement input and output must use float16");
        }

        if (input.shape.length !== 4 || output.shape.length !== 4) {
            throw new Error("the ONNX enhancement tensors must have four dimensions");
        }

        const inputDims: number[] = [];
        for (const dimension of input.shape) {
            if (
                typeof dimension !== "number" ||
                !Number.isSafeInteger(dimension) ||
                dimension <= 0
            ) {
                throw new Error("the ONNX enhancement input must use a fixed valid shape");
            }

            inputDims.push(dimension);
        }

        if (inputDims[0] !== 1) {
            throw new Error("the ONNX enhancement batch size must be one");
        }

        let width: number;
        let height: number;
        if (inputDims[1] === 1) {
            height = inputDims[2];
            width = inputDims[3];
        } else if (inputDims[3] === 1) {
            height = inputDims[1];
            width = inputDims[2];
        } else {
            throw new Error(
                "the ONNX enhancement input must have one luminance channel in NCHW or NHWC layout",
            );
        }

        const outputDims: number[] = [];
        for (const dimension of output.shape) {
            if (
                typeof dimension !== "number" ||
                !Number.isSafeInteger(dimension) ||
                dimension <= 0
            ) {
                throw new Error("the ONNX enhancement output must use a fixed valid shape");
            }

            outputDims.push(dimension);
        }

        if (outputDims.some((dimension, index) => dimension !== inputDims[index])) {
            throw new Error("the ONNX enhancement output shape must match its input shape");
        }

        this.inputName = input.name;
        this.outputName = output.name;
        this.modelWidth = width;
        this.modelHeight = height;

        return inputDims;
    }
}
