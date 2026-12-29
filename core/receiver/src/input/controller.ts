import { EventEmitter, type EventSubscription } from "../events";
import { Logger } from "../logging";
import { KeyboardInputState } from "./keyboard";
import { DEFAULT_KEYBOARD_LOCK_CODES, KeyboardLockController } from "./keyboard-lock";
import { MouseInputState } from "./mouse";
import { PointerLockController } from "./pointer";
import type { InputControllerOptions, InputMessage } from "./index";
import { encodeInputMessage } from "./protocol";

/**
 * Captures browser input and emits MessagePack accepted by the sender's input
 * worker.
 */
export class InputController {
    private readonly element: HTMLElement;
    private readonly send: InputControllerOptions["send"];
    private readonly keyboard: KeyboardInputState;
    private readonly keyboardLock: KeyboardLockController;
    private readonly mouse: MouseInputState;
    private readonly pointerLock: PointerLockController;
    private windowListeners?: EventSubscription;
    private documentListeners?: EventSubscription;
    private elementListeners?: EventSubscription;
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
     * Repeated calls are safe. Keyboard events targeting editable elements are
     * left to the page so forms remain usable; pointer capture still follows
     * the configured element behavior.
     */
    public start(): void {
        if (this.active) {
            return;
        }

        this.active = true;

        this.windowListeners = new EventEmitter(window).on({
            keydown: {
                listener: (event) => {
                    if (
                        event.ctrlKey &&
                        event.shiftKey &&
                        event.code === "KeyM" &&
                        (document.pointerLockElement === this.element ||
                            document.fullscreenElement !== null)
                    ) {
                        event.preventDefault();
                        event.stopImmediatePropagation();
                        this.releaseAll();
                        this.keyboardLock.unlock();
                        this.pointerLock.release();

                        if (document.fullscreenElement !== null) {
                            void document.exitFullscreen().catch(() => {});
                        }

                        Logger.info("input", "capture released by emergency shortcut", {
                            shortcut: "Ctrl+Shift+M",
                        });

                        return;
                    }

                    this.keyboard.keyDown(event);
                },
                capture: true,
            },
            keyup: {
                listener: (event) => {
                    this.keyboard.keyUp(event);
                },
                capture: true,
            },
            blur: () => {
                // Losing focus hides key-up and button-up events, so release everything
                // remotely to avoid stuck input on the host.
                this.releaseAll();
            },
        });

        this.documentListeners = new EventEmitter(document).on({
            visibilitychange: () => {
                // Hidden pages do not receive reliable keyboard and pointer transitions.
                if (document.visibilityState !== "visible") {
                    this.releaseAll();
                }
            },
            pointerlockchange: () => {
                // Leaving pointer lock ends relative movement. Release held state before
                // the application resumes native cursor interaction.
                if (document.pointerLockElement !== this.element) {
                    this.releaseAll();
                }
            },
            mousemove: {
                listener: (event) => {
                    this.mouse.move(event);
                },
                capture: true,
            },
            mousedown: {
                listener: (event) => {
                    this.mouse.buttonDown(event);
                },
                capture: true,
            },
            mouseup: {
                listener: (event) => {
                    this.mouse.buttonUp(event);
                },
                capture: true,
            },
            wheel: {
                listener: (event) => {
                    this.mouse.wheel(event);
                },
                capture: true,
                passive: false,
            },
        });

        this.elementListeners = new EventEmitter(this.element).on({
            click: () => {
                this.pointerLock.handleClick();
            },
            contextmenu: (event) => {
                event.preventDefault();
            },
        });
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
        this.windowListeners?.dispose();
        this.documentListeners?.dispose();
        this.elementListeners?.dispose();
        this.windowListeners = undefined;
        this.documentListeners = undefined;
        this.elementListeners = undefined;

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

    private emit(message: InputMessage): void {
        try {
            this.send(encodeInputMessage(message));
        } catch {
            // A closed data channel must not leave local input state stuck.
        }
    }
}
