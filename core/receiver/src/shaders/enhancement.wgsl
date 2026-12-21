struct EnhancementParameters {
    // Size of one source texel. Four diagonal samples placed half a texel
    // around the center reconstruct a separable [1, 2, 1] Gaussian with
    // bilinear filtering.
    texel_size: vec2f,
    // Strength of the luminance high-pass signal. One is already a strong
    // enhancement, so the TypeScript API maps its intuitive 0..1 range here.
    sharpness: f32,
    // Suppresses low-amplitude detail, mostly codec noise, in flat areas.
    noise_threshold: f32,
    // Uniform saturation multiplier.
    saturation: f32,
    // Additional chroma boost weighted toward less-saturated colors.
    vibrance: f32,
    padding: vec2f,
};

struct VertexOutput {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
};

@group(0) @binding(0) var source_sampler: sampler;
@group(0) @binding(1) var source_texture: texture_2d<f32>;
@group(0) @binding(2) var<uniform> parameters: EnhancementParameters;

@vertex
fn vertex_main(@builtin(vertex_index) index: u32) -> VertexOutput {
    // One oversized triangle covers the full render target without an index
    // or vertex buffer.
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

@fragment
fn fragment_main(input: VertexOutput) -> @location(0) vec4f {
    let center = textureSample(source_texture, source_sampler, input.uv);
    let half_texel = parameters.texel_size * 0.5;

    // Sampling midway between four texels makes each bilinear fetch return
    // the average of that 2x2 block. The four diagonal fetches together form
    // the 3x3 Gaussian kernel [1 2 1; 2 4 2; 1 2 1] / 16 in four fetches.
    let upper_left = textureSample(
        source_texture,
        source_sampler,
        input.uv + vec2f(-half_texel.x, -half_texel.y),
    );

    let upper_right = textureSample(
        source_texture,
        source_sampler,
        input.uv + vec2f(half_texel.x, -half_texel.y),
    );

    let lower_left = textureSample(
        source_texture,
        source_sampler,
        input.uv + vec2f(-half_texel.x, half_texel.y),
    );

    let lower_right = textureSample(
        source_texture,
        source_sampler,
        input.uv + vec2f(half_texel.x, half_texel.y),
    );

    let rec709 = vec3f(0.2126, 0.7152, 0.0722);
    let center_luma = dot(center.rgb, rec709);
    let blurred_luma = dot(
        (upper_left.rgb + upper_right.rgb + lower_left.rgb + lower_right.rgb) * 0.25,
        rec709,
    );

    // Sharpen luminance only. Sharpening RGB independently would create
    // colored fringes around high-contrast edges and amplify chroma artifacts.
    // The dead zone discards tiny differences typical of codec noise, while
    // the clamped delta prevents strong unsharp-mask halos at hard edges.
    let detail = center_luma - blurred_luma;
    let gated_detail = sign(detail) * max(abs(detail) - parameters.noise_threshold, 0.0);
    let luma_delta = clamp(gated_detail * parameters.sharpness * 2.0, -0.08, 0.08);

    // Work in the display-encoded domain already present in rgba8unorm. This
    // avoids two per-channel sRGB transfers per frame, and sharpening
    // perceptual edges is preferable for compressed game video. Saturation
    // scales chroma around Rec.709 luma so brightness stays stable.
    let maximum = max(max(center.r, center.g), center.b);
    let minimum = min(min(center.r, center.g), center.b);
    let relative_saturation = select(
        0.0,
        clamp((maximum - minimum) / max(maximum, 0.0001), 0.0, 1.0),
        maximum > 0.0001,
    );
    
    let vibrance_weight = 1.0 - relative_saturation;
    let color_scale = parameters.saturation * (1.0 + parameters.vibrance * vibrance_weight);
    let colored = vec3f(center_luma) + (center.rgb - vec3f(center_luma)) * color_scale;

    return vec4f(clamp(colored + vec3f(luma_delta), vec3f(0.0), vec3f(1.0)), center.a);
}
