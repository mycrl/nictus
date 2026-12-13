import { encode } from "@msgpack/msgpack";

import { KeyboardInputState } from "./keyboard";
import { DEFAULT_KEYBOARD_LOCK_CODES, KeyboardLockController } from "./keyboard-lock";
import { MouseInputState } from "./mouse";
import { PointerLockController } from "./pointer";
import type { InputControllerOptions, InputMessage } from "./index";

/**
 * Captures browser input and emits MessagePack accepted by the node input
 * worker.
 */
export class InputController {
    private readonly element: HTMLElement;
    private readonly send: InputControllerOptions["send"];
    private readonly keyboard: KeyboardInputState;
    private readonly keyboardLock: KeyboardLockController;
    private readonly mouse: MouseInputState;
    private readonly pointerLock: PointerLockController;
    private active = false;

    public constructor({
        element,
        send,
        inputGeometry,
        preventDefault = true,
        pointerLockOnClick = true,
    }: InputControllerOptions) {
        this.element = element;
        this.send = send;
        this.keyboard = new KeyboardInputState((message) => this.emit(message), preventDefault);
        this.keyboardLock = new KeyboardLockController();
        this.pointerLock = new PointerLockController(element, pointerLockOnClick);
        this.mouse = new MouseInputState(
            element,
            (message) => this.emit(message),
            preventDefault,
            inputGeometry,
        );
    }

    /**
     * Returns whether DOM listeners are currently installed.
     */
    public get isActive(): boolean {
        return this.active;
    }

    /**
     * Starts capturing keyboard, pointer, button, and wheel events.
     *
     * Repeated calls are safe. Editable targets are ignored so application
     * forms remain usable while remote input is enabled.
     */
    public start(): void {
        if (this.active) {
            return;
        }

        this.active = true;

        window.addEventListener("keydown", this.handleKeyDown, true);
        window.addEventListener("keyup", this.handleKeyUp, true);
        window.addEventListener("blur", this.handleBlur);

        document.addEventListener("visibilitychange", this.handleVisibility);
        document.addEventListener("mousemove", this.handleMouseMove, true);
        document.addEventListener("mousedown", this.handleMouseDown, true);
        document.addEventListener("mouseup", this.handleMouseUp, true);
        document.addEventListener("pointerlockchange", this.handlePointerLockChange);
        document.addEventListener("wheel", this.handleWheel, {
            capture: true,
            passive: false,
        });

        this.element.addEventListener("click", this.handleClick);
        this.element.addEventListener("contextmenu", this.handleContextMenu);
    }

    /**
     * Stops capture and releases every locally pressed key and mouse button.
     *
     * Repeated calls are safe.
     */
    public stop(): void {
        if (!this.active) {
            return;
        }

        this.releaseAll();

        this.active = false;

        window.removeEventListener("keydown", this.handleKeyDown, true);
        window.removeEventListener("keyup", this.handleKeyUp, true);
        window.removeEventListener("blur", this.handleBlur);

        document.removeEventListener("visibilitychange", this.handleVisibility);
        document.removeEventListener("mousemove", this.handleMouseMove, true);
        document.removeEventListener("mousedown", this.handleMouseDown, true);
        document.removeEventListener("mouseup", this.handleMouseUp, true);
        document.removeEventListener("pointerlockchange", this.handlePointerLockChange);
        document.removeEventListener("wheel", this.handleWheel, true);

        this.element.removeEventListener("click", this.handleClick);
        this.element.removeEventListener("contextmenu", this.handleContextMenu);

        this.pointerLock.release();
    }

    /**
     * Releases input capture without closing the streaming connection.
     */
    public dispose(): void {
        this.stop();
    }

    /**
     * Requests pointer lock with unadjusted movement when available.
     */
    public requestPointerLock(): Promise<void> {
        return this.pointerLock.requestPointerLock();
    }

    /**
     * Enables pointer lock when the attached element is clicked.
     */
    public setPointerLockOnClick(enabled: boolean): void {
        this.pointerLock.setPointerLockOnClick(enabled);
    }

    /**
     * Selects absolute or relative pointer input from host cursor visibility.
     */
    public setHostCursorVisible(visible: boolean): void {
        this.mouse.setHostCursorVisible(visible);
    }

    /**
     * Requests Keyboard Lock for browser-reserved key combinations.
     *
     * Keyboard Lock only affects key handling while the document is fullscreen.
     * Call this from a fullscreen button gesture so the browser can associate
     * the request with user activation.
     */
    public lockKeyboard(codes: readonly string[] = DEFAULT_KEYBOARD_LOCK_CODES): Promise<boolean> {
        return this.keyboardLock.lock(codes);
    }

    /**
     * Releases a previous Keyboard Lock request.
     */
    public unlockKeyboard(): void {
        this.keyboardLock.unlock();
    }

    /**
     * Emits release events for every locally held key and button.
     */
    public releaseAll(): void {
        this.keyboard.releaseAll();
        this.mouse.releaseAll();
    }

    private readonly handleKeyDown = (event: KeyboardEvent): void => {
        if (this.active) {
            this.keyboard.keyDown(event);
        }
    };

    private readonly handleKeyUp = (event: KeyboardEvent): void => {
        if (this.active) {
            this.keyboard.keyUp(event);
        }
    };

    private readonly handleMouseMove = (event: MouseEvent): void => {
        if (this.active) {
            this.mouse.move(event);
        }
    };

    private readonly handleMouseDown = (event: MouseEvent): void => {
        if (this.active) {
            this.mouse.buttonDown(event);
        }
    };

    private readonly handleMouseUp = (event: MouseEvent): void => {
        if (this.active) {
            this.mouse.buttonUp(event);
        }
    };

    private readonly handleWheel = (event: WheelEvent): void => {
        if (this.active) {
            this.mouse.wheel(event);
        }
    };

    private readonly handleClick = (): void => {
        if (this.active) {
            this.pointerLock.handleClick();
        }
    };

    private readonly handleContextMenu = (event: Event): void => {
        if (this.active) {
            event.preventDefault();
        }
    };

    private readonly handleBlur = (): void => {
        // Losing focus hides key-up and button-up events, so release everything
        // remotely to avoid stuck input on the host.
        this.releaseAll();
    };

    private readonly handleVisibility = (): void => {
        // Hidden pages do not receive reliable keyboard and pointer transitions.
        if (document.visibilityState !== "visible") {
            this.releaseAll();
        }
    };

    private readonly handlePointerLockChange = (): void => {
        // Leaving pointer lock ends relative movement. Release held state before
        // the application resumes native cursor interaction.
        if (document.pointerLockElement !== this.element) {
            this.releaseAll();
        }
    };

    private emit(message: InputMessage): void {
        try {
            this.send(encode(message));
        } catch {
            // A closed data channel must not leave local input state stuck.
        }
    }
}
