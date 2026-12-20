/**
 * Resolves and reads a WGSL asset shipped with the browser receiver.
 *
 * The URL remains a static `new URL(..., import.meta.url)` expression so the
 * application bundler can emit an address for the file without requiring a
 * Vite-specific raw import. Shader text is fetched only when its renderer is
 * initialized and is then reused by compiled pipelines.
 */
export async function loadShader(url: URL): Promise<string> {
    const response = await fetch(url);
    if (!response.ok) {
        throw new Error(`failed to load shader ${url.pathname}: HTTP ${response.status}`);
    }

    return response.text();
}

export const frameShaderUrl = new URL("./frame.wgsl", import.meta.url);
export const onnxLumaShaderUrl = new URL("./onnx-luma.wgsl", import.meta.url);
export const onnxResidualShaderUrl = new URL("./onnx-residual.wgsl", import.meta.url);
