struct PackParameters {
    width: u32,
    height: u32,
    pixel_count: u32,
    // Keeps the uniform buffer at the required 16-byte alignment.
    padding: u32,
};

// The input is the renderer's rgba8unorm decoded frame. It already contains
// normalized channels in [0, 1]. The output buffer is the external GPU tensor
// consumed by ONNX Runtime, so its byte layout must match float16[1, 1, H, W].
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> packed_luma: array<u32>;
@group(0) @binding(2) var<uniform> parameters: PackParameters;

@compute @workgroup_size(256)
fn pack_luma(@builtin(global_invocation_id) invocation: vec3<u32>) {
    // A storage word is 32 bits. Two 16-bit floats share each word so the
    // shader never needs read-modify-write races from adjacent invocations.
    let word_index = invocation.x;
    let first_pixel = word_index * 2u;
    if (first_pixel >= parameters.pixel_count) {
        return;
    }

    // Texture coordinates are two-dimensional, while the ONNX tensor packs
    // pixels linearly in row-major order.
    let first_coord = vec2<u32>(
        first_pixel % parameters.width,
        first_pixel / parameters.width,
    );

    let first_color = textureLoad(source, first_coord, 0);

    // Use the same sRGB-encoded Rec. 709 luma weights as the training contract.
    // The model only learns a luma residual; chroma remains in the source.
    let first_luma = dot(first_color.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));

    var second_luma = 0.0;
    let second_pixel = first_pixel + 1u;
    if (second_pixel < parameters.pixel_count) {
        let second_coord = vec2<u32>(
            second_pixel % parameters.width,
            second_pixel / parameters.width,
        );

        let second_color = textureLoad(source, second_coord, 0);
        second_luma = dot(second_color.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
    }

    // pack2x16float converts both f32 values to IEEE-754 binary16 and places
    // the first value in the low 16 bits. An odd final pixel leaves the high
    // half as zero; ONNX only reads pixel_count elements from the tensor.
    packed_luma[word_index] = pack2x16float(vec2<f32>(first_luma, second_luma));
}
