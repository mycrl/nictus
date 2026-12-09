import type { MouseButton } from "./index.js";

const WHEEL_DELTA = 120;
const PIXELS_PER_WHEEL_NOTCH = 100;
const PAGE_WHEEL_NOTCHES = 3;
const U16_MAX = 0xffff;
const I32_MIN = -0x80000000;
const I32_MAX = 0x7fffffff;

/**
 * Maps the DOM MouseEvent button index to the remote protocol name.
 */
export function buttonFromEvent(button: number): MouseButton | null {
    switch (button) {
        case 0:
            return "left";
        case 1:
            return "middle";
        case 2:
            return "right";
        case 3:
            return "x1";
        case 4:
            return "x2";
        default:
            return null;
    }
}

/**
 * Converts pixel, line, and page wheel modes into protocol wheel units.
 */
export function normalizedWheelDelta(delta: number, mode: number): number {
    switch (mode) {
        case WheelEvent.DOM_DELTA_LINE:
            return delta * WHEEL_DELTA;
        case WheelEvent.DOM_DELTA_PAGE:
            return delta * WHEEL_DELTA * PAGE_WHEEL_NOTCHES;
        default:
            return delta * (WHEEL_DELTA / PIXELS_PER_WHEEL_NOTCH);
    }
}

/**
 * Converts a local pixel coordinate into the host's 0..65535 range.
 */
export function normalizeCoordinate(value: number, extent: number): number {
    return Math.round((value / extent) * U16_MAX);
}

/**
 * Clamps movement to the native input protocol's signed 32-bit range.
 */
export function clampI32(value: number): number {
    return Math.min(I32_MAX, Math.max(I32_MIN, value));
}

/**
 * Returns the visible video content rectangle, excluding letterbox padding.
 */
export function contentArea(element: HTMLElement): DOMRect {
    const bounds = element.getBoundingClientRect();
    if (
        !(element instanceof HTMLVideoElement) ||
        element.videoWidth <= 0 ||
        element.videoHeight <= 0
    ) {
        return bounds;
    }

    const scale = Math.min(bounds.width / element.videoWidth, bounds.height / element.videoHeight);
    const width = element.videoWidth * scale;
    const height = element.videoHeight * scale;
    return new DOMRect(
        bounds.left + (bounds.width - width) / 2,
        bounds.top + (bounds.height - height) / 2,
        width,
        height,
    );
}

/**
 * Returns whether a browser target should retain native keyboard behavior.
 */
export function isEditableTarget(target: EventTarget | null): boolean {
    if (!(target instanceof HTMLElement)) {
        return false;
    }

    return (
        target.isContentEditable ||
        target.tagName === "INPUT" ||
        target.tagName === "TEXTAREA" ||
        target.tagName === "SELECT"
    );
}
