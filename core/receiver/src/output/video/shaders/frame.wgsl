struct VertexOutput {
    @builtin(position) position: vec4f,
    // Texture coordinates interpolated across the full-screen triangle.
    @location(0) uv: vec2f,
};

@vertex
fn vertex_main(@builtin(vertex_index) index: u32) -> VertexOutput {
    // One oversized triangle covers the viewport without an index buffer.
    var positions = array<vec2f, 3>(
        vec2f(-1.0, -1.0),
        vec2f(3.0, -1.0),
        vec2f(-1.0, 3.0),
    );

    // Map the same triangle to [0, 1] texture space. The clip-space positions
    // above and these coordinates are ordered to keep the image upright.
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
    // Linear filtering lets the renderer fit the video into the viewport while
    // the viewport itself excludes letterbox areas from pointer geometry.
    return textureSample(frame_texture, frame_sampler, input.uv);
}
