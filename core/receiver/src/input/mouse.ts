import { buttonFromEvent, clampI32, normalizedWheelDelta } from "./dom";
import type { InputGeometry, InputMessage, KeyState, MouseButton } from "./index";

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
    private hostCursorVisible = true;

    public constructor(
        private readonly element: HTMLElement,
        private readonly emitMessage: MessageEmitter,
        private readonly preventDefault: boolean,
        private readonly resolveInputGeometry?: (element: HTMLElement) => InputGeometry,
    ) {}

    /**
     * Emits absolute positions while the host cursor is visible and relative
     * movement while the host cursor is hidden.
     */
    public move(event: MouseEvent): void {
        if (!this.shouldHandle(event)) {
            return;
        }

        if (this.hostCursorVisible && document.pointerLockElement !== this.element) {
            this.emitAbsoluteMove(event);

            return;
        }

        const geometry = this.resolveInputGeometry?.(this.element) ?? {
            area: this.element.getBoundingClientRect(),
            scaleX: 1,
            scaleY: 1,
        };
        const pointerLocked = document.pointerLockElement === this.element;

        this.emitRelativeMove(
            event.movementX,
            event.movementY,
            event,
            pointerLocked ? 1 : validScale(geometry.scaleX),
            pointerLocked ? 1 : validScale(geometry.scaleY),
        );
    }

    /**
     * Emits one mouse-button down transition.
     */
    public buttonDown(event: MouseEvent): void {
        if (this.hostCursorVisible && document.pointerLockElement !== this.element) {
            this.emitAbsoluteMove(event);
        }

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

    /**
     * Selects absolute or relative pointer messages from host cursor
     * visibility.
     */
    public setHostCursorVisible(visible: boolean): void {
        if (this.hostCursorVisible === visible) {
            return;
        }

        this.hostCursorVisible = visible;
        this.mouseDeltaX = 0;
        this.mouseDeltaY = 0;
    }

    private emitAbsoluteMove(event: MouseEvent): void {
        const geometry = this.resolveInputGeometry?.(this.element) ?? {
            area: this.element.getBoundingClientRect(),
        };

        const { area } = geometry;
        if (
            area.width <= 0 ||
            area.height <= 0 ||
            event.clientX < area.left ||
            event.clientX > area.right ||
            event.clientY < area.top ||
            event.clientY > area.bottom
        ) {
            return;
        }

        this.emitMessage({
            mouse: {
                moveAbsolute: {
                    x: normalizeCoordinate(event.clientX - area.left, area.width),
                    y: normalizeCoordinate(event.clientY - area.top, area.height),
                },
            },
        });
        if (this.preventDefault) {
            event.preventDefault();
        }
    }

    private emitRelativeMove(
        movementX: number,
        movementY: number,
        event: MouseEvent,
        scaleX = 1,
        scaleY = 1,
    ): void {
        // Accumulate sub-pixel/movement values and send whole integer deltas.
        // The remainder stays local so low-motion input is not lost.
        this.mouseDeltaX += movementX * scaleX;
        this.mouseDeltaY += movementY * scaleY;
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
        // visible video content belong to the remote desktop.
        if (document.pointerLockElement === this.element) {
            return true;
        }

        const geometry = this.resolveInputGeometry?.(this.element);
        if (geometry) {
            const { area } = geometry;
            if (
                area.width <= 0 ||
                area.height <= 0 ||
                event.clientX < area.left ||
                event.clientX > area.right ||
                event.clientY < area.top ||
                event.clientY > area.bottom
            ) {
                return false;
            }
        }

        return event.target instanceof Node && this.element.contains(event.target);
    }
}

function validScale(scale: number): number {
    return Number.isFinite(scale) && scale > 0 ? scale : 1;
}

function normalizeCoordinate(value: number, extent: number): number {
    return Math.max(0, Math.min(65_535, Math.round((value / extent) * 65_535)));
}
