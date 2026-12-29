/**
 * Pixel rectangle used by the WebGPU video renderer for an aspect-fitted frame.
 */
export interface WebGpuViewport {
    /**
     * Left offset in canvas pixels.
     */
    x: number;
    /**
     * Top offset in canvas pixels.
     */
    y: number;
    /**
     * Visible video width in canvas pixels.
     */
    width: number;
    /**
     * Visible video height in canvas pixels.
     */
    height: number;
}

/**
 * Calculates an aspect-fit viewport centered in the target texture.
 */
export function fitViewport(
    targetWidth: number,
    targetHeight: number,
    sourceWidth: number,
    sourceHeight: number,
): WebGpuViewport {
    const scale = Math.min(targetWidth / sourceWidth, targetHeight / sourceHeight);
    const width = Math.max(1, Math.floor(sourceWidth * scale));
    const height = Math.max(1, Math.floor(sourceHeight * scale));

    return {
        x: Math.floor((targetWidth - width) / 2),
        y: Math.floor((targetHeight - height) / 2),
        width,
        height,
    };
}
