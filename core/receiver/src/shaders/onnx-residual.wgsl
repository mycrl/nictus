struct PostParameters {
    width: u32,
    height: u32,
    pixel_count: u32,
    // Applied before fusion. It allows conservative tuning without retraining
    // the model; the current implementation uses 1.0.
    residual_scale: f32,
};

struct VertexOutput {
    @builtin(position) position: vec4f,
};

// The output tensor has the same packed FP16 layout as the input. The source
// texture is read again so the model only supplies a luma correction and the
// original chroma and alpha are preserved.
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var<storage, read> residual: array<u32>;
@group(0) @binding(2) var<uniform> parameters: PostParameters;

@vertex
fn vertex_main(@builtin(vertex_index) index: u32) -> VertexOutput {
    // A full-viewport triangle renders exactly one output texel per invocation.
    var positions = array<vec2f, 3>(
        vec2f(-1.0, -1.0),
        vec2f(3.0, -1.0),
        vec2f(-1.0, 3.0),
    );

    var output: VertexOutput;
    output.position = vec4f(positions[index], 0.0, 1.0);

    return output;
}

@fragment
fn fragment_main(@builtin(position) position: vec4f) -> @location(0) vec4f {
    // Fragment positions include a half-pixel center. Truncation selects the
    // integer texel whose coordinates match the linear packed tensor index.
    let coord = vec2<u32>(position.xy);
    let pixel_index = coord.y * parameters.width + coord.x;
    let pair = unpack2x16float(residual[pixel_index / 2u]);

    // Even pixels use the low FP16 value in the word; odd pixels use the high
    // value. This matches the packing order in onnx-luma.wgsl.
    let delta = select(pair.x, pair.y, (pixel_index & 1u) == 1u);
    let color = textureLoad(source, coord, 0);
    let luma = dot(color.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));

    // Clamp the restored luminance first, then apply the same delta to R, G,
    // and B so channel differences remain unchanged. A zero residual reproduces
    // the source texel exactly.
    let restored = clamp(luma + delta * parameters.residual_scale, 0.0, 1.0);
    let rgb = clamp(color.rgb + vec3<f32>(restored - luma), vec3f(0.0), vec3f(1.0));

    return vec4f(rgb, color.a);
}
