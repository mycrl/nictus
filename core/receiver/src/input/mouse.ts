import {
    buttonFromEvent,
    clampI32,
    contentArea,
    normalizeCoordinate,
    normalizedWheelDelta,
} from "./dom";
import type { InputMessage, KeyState, MouseButton } from "./index";

type MessageEmitter = (message: InputMessage) => void;

/**
 * Tracks pointer, button, wheel, and accumulated movement state.
 *
 * DOM listeners remain in InputController. This class decides whether an event
 * belongs to the configured content area and converts it into remote messages.
 */
export class MouseInputState {
    private readonly pressedButtons = new Map<number, MouseButton>();
    private mouseDeltaX = 0;
    private mouseDeltaY = 0;
    private wheelX = 0;
    private wheelY = 0;

    public constructor(
        private readonly element: HTMLElement,
        private readonly emitMessage: MessageEmitter,
        private readonly preventDefault: boolean,
        private readonly resolveContentArea?: (element: HTMLElement) => DOMRect,
    ) {}

    /**
     * Emits relative movement under pointer lock, otherwise absolute position.
     */
    public move(event: MouseEvent): void {
        if (document.pointerLockElement === this.element) {
            this.emitRelativeMove(event);

            return;
        }

        this.emitAbsoluteMove(event);
    }

    /**
     * Emits one mouse-button down transition.
     */
    public buttonDown(event: MouseEvent): void {
        this.updateButton(event, "down");
    }

    /**
     * Emits one mouse-button up transition.
     */
    public buttonUp(event: MouseEvent): void {
        this.updateButton(event, "up");
    }

    /**
     * Normalizes wheel modes and emits horizontal and vertical deltas.
     */
    public wheel(event: WheelEvent): void {
        if (!this.shouldHandle(event)) {
            return;
        }

        if (this.preventDefault) {
            event.preventDefault();
        }

        this.wheelX += normalizedWheelDelta(event.deltaX, event.deltaMode);
        this.wheelY += normalizedWheelDelta(event.deltaY, event.deltaMode);
        const deltaX = clampI32(Math.trunc(this.wheelX));
        const deltaY = clampI32(Math.trunc(this.wheelY));
        if (deltaX === 0 && deltaY === 0) {
            return;
        }

        this.wheelX -= deltaX;
        this.wheelY -= deltaY;
        if (deltaX !== 0) {
            this.emitMessage({ mouse: { horizontalWheel: { delta: deltaX } } });
        }

        if (deltaY !== 0) {
            this.emitMessage({ mouse: { wheel: { delta: deltaY } } });
        }
    }

    /**
     * Releases every tracked button and discards partial movement.
     */
    public releaseAll(): void {
        for (const button of this.pressedButtons.values()) {
            this.emitMessage({
                mouse: { button: { button, state: "up" } },
            });
        }

        this.pressedButtons.clear();
        this.mouseDeltaX = 0;
        this.mouseDeltaY = 0;
        this.wheelX = 0;
        this.wheelY = 0;
    }

    private emitRelativeMove(event: MouseEvent): void {
        // Accumulate sub-pixel/movement values and send whole integer deltas.
        // The remainder stays local so low-motion input is not lost.
        this.mouseDeltaX += event.movementX;
        this.mouseDeltaY += event.movementY;
        const dx = clampI32(Math.trunc(this.mouseDeltaX));
        const dy = clampI32(Math.trunc(this.mouseDeltaY));

        if (dx === 0 && dy === 0) {
            return;
        }

        this.mouseDeltaX -= dx;
        this.mouseDeltaY -= dy;
        if (this.preventDefault) {
            event.preventDefault();
        }

        this.emitMessage({ mouse: { moveRelative: { dx, dy } } });
    }

    private emitAbsoluteMove(event: MouseEvent): void {
        // Pointer coordinates are relative to the visible video content, not the
        // letterboxed element bounds.
        const rect = this.resolveContentArea?.(this.element) ?? contentArea(this.element);
        if (
            rect.width <= 0 ||
            rect.height <= 0 ||
            event.clientX < rect.left ||
            event.clientX > rect.right ||
            event.clientY < rect.top ||
            event.clientY > rect.bottom
        ) {
            return;
        }

        const x = normalizeCoordinate(event.clientX - rect.left, rect.width);
        const y = normalizeCoordinate(event.clientY - rect.top, rect.height);
        if (this.preventDefault) {
            event.preventDefault();
        }

        this.emitMessage({ mouse: { moveAbsolute: { x, y } } });
    }

    private updateButton(event: MouseEvent, state: KeyState): void {
        const button = buttonFromEvent(event.button);
        if (!button) {
            return;
        }

        const pressed = this.pressedButtons.has(event.button);
        if (!pressed && !this.shouldHandle(event)) {
            return;
        }

        if (this.preventDefault) {
            event.preventDefault();
        }

        if (state === "down") {
            if (pressed) {
                return;
            }

            this.pressedButtons.set(event.button, button);
        } else {
            this.pressedButtons.delete(event.button);
        }

        this.emitMessage({ mouse: { button: { button, state } } });
    }

    private shouldHandle(event: MouseEvent): boolean {
        // Pointer lock grants global capture. Without it, only events inside the
        // attached element belong to the remote desktop.
        if (document.pointerLockElement === this.element) {
            return true;
        }

        return event.target instanceof Node && this.element.contains(event.target);
    }
}
