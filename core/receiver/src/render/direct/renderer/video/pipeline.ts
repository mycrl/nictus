import type { WebGpuViewport } from "./viewport";

const FRAME_SHADER = `
struct VertexOutput {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
};

@vertex
fn vertex_main(@builtin(vertex_index) index: u32) -> VertexOutput {
    var positions = array<vec2f, 3>(
        vec2f(-1.0, -1.0),
        vec2f(3.0, -1.0),
        vec2f(-1.0, 3.0),
    );
    var uvs = array<vec2f, 3>(
        vec2f(0.0, 1.0),
        vec2f(2.0, 1.0),
        vec2f(0.0, -1.0),
    );

    var output: VertexOutput;
    output.position = vec4f(positions[index], 0.0, 1.0);
    output.uv = uvs[index];

    return output;
}

@group(0) @binding(0) var frame_sampler: sampler;
@group(0) @binding(1) var frame_texture: texture_2d<f32>;

@fragment
fn fragment_main(input: VertexOutput) -> @location(0) vec4f {
    return textureSample(frame_texture, frame_sampler, input.uv);
}
`;

/**
 * Presentation pipeline used after the decoded frame reaches a GPUTexture.
 */
export class WebGpuPipelines {
    private readonly pipeline: GPURenderPipeline;
    private readonly sampler: GPUSampler;

    private constructor(
        private readonly device: GPUDevice,
        pipeline: GPURenderPipeline,
        sampler: GPUSampler,
    ) {
        this.pipeline = pipeline;
        this.sampler = sampler;
    }

    /**
     * Creates and validates the presentation pipeline.
     */
    public static async create(
        device: GPUDevice,
        format: GPUTextureFormat,
    ): Promise<WebGpuPipelines> {
        device.pushErrorScope("validation");
        let scopeOpen = true;

        try {
            const shader = device.createShaderModule({
                label: "nictus-frame-presentation",
                code: FRAME_SHADER,
            });

            await assertShaderValid(shader);

            const pipeline = device.createRenderPipeline({
                label: "nictus-frame-presentation",
                layout: "auto",
                vertex: {
                    module: shader,
                    entryPoint: "vertex_main",
                },
                fragment: {
                    module: shader,
                    entryPoint: "fragment_main",
                    targets: [{ format }],
                },
                primitive: {
                    topology: "triangle-list",
                },
            });

            const sampler = device.createSampler({
                magFilter: "linear",
                minFilter: "linear",
                addressModeU: "clamp-to-edge",
                addressModeV: "clamp-to-edge",
            });

            const error = await device.popErrorScope();
            scopeOpen = false;
            if (error) {
                throw new Error(`WebGPU presentation setup failed: ${error.message}`);
            }

            return new WebGpuPipelines(device, pipeline, sampler);
        } catch (error) {
            if (scopeOpen) {
                await device.popErrorScope().catch(() => null);
            }

            throw error;
        }
    }

    /**
     * Draws one frame texture into the canvas.
     */
    public encodeTexture(
        encoder: GPUCommandEncoder,
        target: GPUTextureView,
        source: GPUTexture,
        viewport: WebGpuViewport,
    ): void {
        const bindGroup = this.device.createBindGroup({
            layout: this.pipeline.getBindGroupLayout(0),
            entries: [
                {
                    binding: 0,
                    resource: this.sampler,
                },
                {
                    binding: 1,
                    resource: source.createView(),
                },
            ],
        });

        const pass = encoder.beginRenderPass({
            colorAttachments: [
                {
                    view: target,
                    clearValue: { r: 0, g: 0, b: 0, a: 1 },
                    loadOp: "clear",
                    storeOp: "store",
                },
            ],
        });

        pass.setViewport(viewport.x, viewport.y, viewport.width, viewport.height, 0, 1);
        pass.setPipeline(this.pipeline);
        pass.setBindGroup(0, bindGroup);
        pass.draw(3);
        pass.end();
    }
}

async function assertShaderValid(shader: GPUShaderModule): Promise<void> {
    const info = await shader.getCompilationInfo();
    const errors = info.messages
        .filter((message) => message.type === "error")
        .map((message) => `line ${message.lineNum}: ${message.message}`);

    if (errors.length > 0) {
        throw new Error(`WebGPU shader compilation failed: ${errors.join("; ")}`);
    }
}
