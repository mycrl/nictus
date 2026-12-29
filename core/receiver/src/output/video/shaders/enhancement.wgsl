// AMD FidelityFX Robust Contrast Adaptive Sharpening (RCAS), ported to WGSL
// for Nictus video enhancement.
//
// Algorithm and constants are derived from the FidelityFX SDK:
// https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK
//
// Copyright (C) 2026 Advanced Micro Devices, Inc.
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.

struct EnhancementParameters {
    // FsrRcasCon output: exp2(-stops), where the public 0..1 sharpness value
    // maps to 2 - 2 * sharpness stops.
    rcas_scale: f32,
    saturation: f32,
    vibrance: f32,
    padding: f32,
};

struct VertexOutput {
    @builtin(position) position: vec4f,
};

@group(0) @binding(0) var source_texture: texture_2d<f32>;
@group(0) @binding(1) var<uniform> parameters: EnhancementParameters;

const RCAS_LIMIT: f32 = 0.25 - 0.0625;

@vertex
fn vertex_main(@builtin(vertex_index) index: u32) -> VertexOutput {
    // One oversized triangle covers the full render target without an index
    // or vertex buffer.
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
    let pixel = vec2<i32>(floor(position.xy));
    let last_pixel = vec2<i32>(textureDimensions(source_texture)) - vec2<i32>(1);

    // RCAS uses the five texels in a cross around the center. Clamp-to-edge
    // keeps border pixels defined while preserving exact texel fetches.
    let b = textureLoad(
        source_texture,
        clamp(pixel + vec2<i32>(0, -1), vec2<i32>(0), last_pixel),
        0,
    );

    let d = textureLoad(
        source_texture,
        clamp(pixel + vec2<i32>(-1, 0), vec2<i32>(0), last_pixel),
        0,
    );
    
    let e = textureLoad(source_texture, pixel, 0);
    let f = textureLoad(
        source_texture,
        clamp(pixel + vec2<i32>(1, 0), vec2<i32>(0), last_pixel),
        0,
    );

    let h = textureLoad(
        source_texture,
        clamp(pixel + vec2<i32>(0, 1), vec2<i32>(0), last_pixel),
        0,
    );

    // FidelityFX's quick luminance approximation, scaled by two.
    let b_luma = b.g + 0.5 * (b.r + b.b);
    let d_luma = d.g + 0.5 * (d.r + d.b);
    let e_luma = e.g + 0.5 * (e.r + e.b);
    let f_luma = f.g + 0.5 * (f.r + f.b);
    let h_luma = h.g + 0.5 * (h.r + h.b);

    // Detect local high-frequency oscillation and reduce sharpening on it.
    let noise = 0.25 * b_luma + 0.25 * d_luma + 0.25 * f_luma + 0.25 * h_luma - e_luma;
    let luma_maximum = max(max(max(b_luma, d_luma), max(e_luma, f_luma)), h_luma);
    let luma_minimum = min(min(min(b_luma, d_luma), min(e_luma, f_luma)), h_luma);
    let luma_range = luma_maximum - luma_minimum;
    let inverse_luma_range = select(
        0.0,
        approximate_reciprocal_medium(luma_range),
        luma_range > 0.0,
    );

    let noise_gate = 1.0 - 0.5 * saturate(abs(noise) * inverse_luma_range);

    let minimum_r = min(min(b.r, d.r), min(f.r, h.r));
    let minimum_g = min(min(b.g, d.g), min(f.g, h.g));
    let minimum_b = min(min(b.b, d.b), min(f.b, h.b));
    let maximum_r = max(max(b.r, d.r), max(f.r, h.r));
    let maximum_g = max(max(b.g, d.g), max(f.g, h.g));
    let maximum_b = max(max(b.b, d.b), max(f.b, h.b));

    // Solve the largest negative lobe that can sharpen without clipping, then
    // clamp it to FidelityFX's maximum natural-looking strength.
    let minimum_luma = min(min(b_luma, d_luma), min(f_luma, h_luma));
    let lower_limiter = select(
        0.0,
        saturate(e_luma / minimum_luma),
        minimum_luma > 0.0,
    );

    let hit_minimum_r =
        minimum_r * reciprocal_or_zero(4.0 * maximum_r) * lower_limiter;

    let hit_minimum_g =
        minimum_g * reciprocal_or_zero(4.0 * maximum_g) * lower_limiter;

    let hit_minimum_b =
        minimum_b * reciprocal_or_zero(4.0 * maximum_b) * lower_limiter;

    let hit_maximum_r =
        (1.0 - maximum_r) * reciprocal_or_zero(4.0 * minimum_r - 4.0);

    let hit_maximum_g =
        (1.0 - maximum_g) * reciprocal_or_zero(4.0 * minimum_g - 4.0);

    let hit_maximum_b =
        (1.0 - maximum_b) * reciprocal_or_zero(4.0 * minimum_b - 4.0);

    let lobe_r = max(-hit_minimum_r, hit_maximum_r);
    let lobe_g = max(-hit_minimum_g, hit_maximum_g);
    let lobe_b = max(-hit_minimum_b, hit_maximum_b);
    let lobe = max(
        -RCAS_LIMIT,
        min(max(max(lobe_r, lobe_g), lobe_b), 0.0),
    ) * parameters.rcas_scale * noise_gate;

    // Apply the cross filter. The denominator is always positive because the
    // lobe is limited to [-0.1875, 0].
    let inverse_weight = approximate_reciprocal_medium(4.0 * lobe + 1.0);
    let sharpened = vec3f(
        (lobe * (b.r + d.r + f.r + h.r) + e.r) * inverse_weight,
        (lobe * (b.g + d.g + f.g + h.g) + e.g) * inverse_weight,
        (lobe * (b.b + d.b + f.b + h.b) + e.b) * inverse_weight,
    );

    // Nictus' optional color adjustment follows the unmodified RCAS output.
    // The AMD algorithm itself ends at `sharpened`.
    let rec709 = vec3f(0.2126, 0.7152, 0.0722);
    let display_luma = dot(sharpened, rec709);
    let maximum = max(max(sharpened.r, sharpened.g), sharpened.b);
    let minimum = min(min(sharpened.r, sharpened.g), sharpened.b);
    let relative_saturation = select(
        0.0,
        clamp((maximum - minimum) / max(maximum, 0.0001), 0.0, 1.0),
        maximum > 0.0001,
    );

    let vibrance_weight = 1.0 - relative_saturation;
    let color_scale =
        parameters.saturation * (1.0 + parameters.vibrance * vibrance_weight);
        
    let colored =
        vec3f(display_luma) + (sharpened - vec3f(display_luma)) * color_scale;

    return vec4f(clamp(colored, vec3f(0.0), vec3f(1.0)), e.a);
}

// FidelityFX's medium-precision reciprocal approximation used by RCAS.
fn approximate_reciprocal_medium(value: f32) -> f32 {
    let estimate = bitcast<f32>(0x7ef19fffu - bitcast<u32>(value));

    return estimate * (-estimate * value + 2.0);
}

// The RCAS clipping equations can contain a zero denominator for flat white or
// black blocks. FidelityFX leaves that platform case undefined; returning zero
// preserves the original color there instead of producing a NaN.
fn reciprocal_or_zero(value: f32) -> f32 {
    return select(0.0, 1.0 / value, value != 0.0);
}
