import { isEditableTarget } from "./dom-input.js";
import { keyFromEvent, keyId } from "./scan-codes.js";
import type { InputKey, InputMessage } from "./index.js";

type MessageEmitter = (message: InputMessage) => void;

/**
 * Tracks locally pressed keys and emits keyboard transitions.
 *
 * The state class does not register DOM listeners. InputController owns the
 * event lifecycle and delegates only relevant events here.
 */
export class KeyboardInputState {
    private readonly pressedKeys = new Map<string, InputKey>();

    public constructor(
        private readonly emitMessage: MessageEmitter,
        private readonly preventDefault: boolean,
    ) {}

    /**
     * Records a key-down transition and suppresses browser auto-repeat events.
     */
    public keyDown(event: KeyboardEvent): void {
        if (isEditableTarget(event.target)) {
            return;
        }

        const id = keyId(event);
        const key = keyFromEvent(event);
        if (!key) {
            return;
        }

        if (this.preventDefault && event.code !== "Escape") {
            event.preventDefault();
        }
        if (event.repeat || this.pressedKeys.has(id)) {
            return;
        }

        this.pressedKeys.set(id, key);
        this.emitMessage({ keyboard: { key, state: "down" } });
    }

    /**
     * Emits key-up using the original pressed key identity when possible.
     */
    public keyUp(event: KeyboardEvent): void {
        const id = keyId(event);
        const key =
            this.pressedKeys.get(id) ??
            (isEditableTarget(event.target) ? null : keyFromEvent(event));
        this.pressedKeys.delete(id);
        if (!key) {
            return;
        }

        if (this.preventDefault && event.code !== "Escape") {
            event.preventDefault();
        }
        this.emitMessage({ keyboard: { key, state: "up" } });
    }

    /**
     * Releases every tracked key before clearing local state.
     */
    public releaseAll(): void {
        for (const key of this.pressedKeys.values()) {
            this.emitMessage({ keyboard: { key, state: "up" } });
        }

        this.pressedKeys.clear();
    }
}
