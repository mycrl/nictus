import type { MouseButton } from "./index";

const WHEEL_DELTA = 120;
const PIXELS_PER_WHEEL_NOTCH = 100;
const PAGE_WHEEL_NOTCHES = 3;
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
 * Clamps movement to the native input protocol's signed 32-bit range.
 */
export function clampI32(value: number): number {
    return Math.min(I32_MAX, Math.max(I32_MIN, value));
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
