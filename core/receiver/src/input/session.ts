import { InputController } from "./controller";
import { EventEmitter, type EventSubscription, type TypedEventTarget } from "../events";
import type { InputControllerOptions } from "./index";
import { Logger } from "../logging";
import { decodeHostCursorState } from "./protocol";

/**
 * Browser input behavior applied when an input element is attached.
 *
 * The element and send callback are supplied by the input session.
 */
export type StreamingInputOptions = Omit<InputControllerOptions, "element" | "send">;

interface InputTransport {
    sendInput(message: Uint8Array): boolean;
    subscribeInputChannelState(listener: (state: RTCDataChannelState) => void): EventSubscription;
    subscribeInputMessages(listener: (message: Uint8Array) => void): EventSubscription;
}

interface InputSessionEvents {
    controlchange: boolean;
    hostcursorchange: boolean;
    pointercapturechange: boolean;
}

/**
 * Coordinates browser input with host pointer visibility and channel lifecycle.
 *
 * Input capture starts only when control is enabled, an element is attached,
 * and the data channel is open. Pointer Lock follows the latest host cursor
 * visibility. Visible cursors use absolute positions; hidden cursors use raw
 * relative movement through Pointer Lock.
 */
export interface InputSession extends TypedEventTarget<InputSessionEvents> {}

export class InputSession extends EventEmitter<InputSession> {
    private input?: InputController;
    private inputElement?: HTMLElement;
    private inputCleanup?: EventSubscription;
    private readonly hostCursorSubscription: EventSubscription;
    private readonly pointerLockSubscription: EventSubscription;
    private controlEnabled = false;
    private hostCursorVisibleValue = true;
    private pointerCaptured = false;
    private closed = false;

    public constructor(
        private readonly transport: InputTransport,
        private inputOptions: StreamingInputOptions = {},
    ) {
        super();

        this.hostCursorSubscription = transport.subscribeInputMessages((message) => {
            const state = decodeHostCursorState(message);
            if (state) {
                this.setHostCursorVisible(state.visible);
            }
        });

        this.pointerLockSubscription = new EventEmitter(document).on({
            pointerlockchange: () => {
                const captured = document.pointerLockElement === this.inputElement;
                this.setPointerCaptured(captured);

                if (captured && this.hostCursorVisibleValue) {
                    document.exitPointerLock();
                }
            },
        }).pointerlockchange;
    }

    public get isControlEnabled(): boolean {
        return this.controlEnabled;
    }

    /**
     * Returns the latest host cursor visibility reported by the agent.
     *
     * The value defaults to `true` until the first host-state message arrives
     * and may therefore be stale while the input channel is disconnected.
     */
    public get hostCursorVisible(): boolean {
        return this.hostCursorVisibleValue;
    }

    /**
     * Returns whether this session currently owns Pointer Lock.
     */
    public get pointerLockActive(): boolean {
        return this.pointerCaptured;
    }

    public attachInput(
        element: HTMLElement,
        options: StreamingInputOptions = this.inputOptions,
    ): void {
        this.detachInput();
        this.inputElement = element;
        this.inputOptions = options;
        this.syncInput();

        Logger.debug("input", "input element attached", {
            controlEnabled: this.controlEnabled,
        });
    }

    public detachInput(): void {
        const hadElement = this.inputElement !== undefined;
        this.stopInput();
        this.inputElement = undefined;

        if (hadElement) {
            Logger.debug("input", "input element detached");
        }
    }

    public setControlEnabled(enabled: boolean): void {
        if (this.closed || this.controlEnabled === enabled) {
            return;
        }

        this.controlEnabled = enabled;
        this.emit("controlchange", enabled);

        Logger.info("input", "remote control state changed", {
            enabled,
            inputAttached: this.inputElement !== undefined,
        });

        if (enabled) {
            this.syncInput();
        } else {
            this.stopInput();
        }
    }

    /**
     * Requests browser Keyboard Lock while a remote input controller exists.
     *
     * Applications should call this from the same user gesture that enters
     * fullscreen. The browser can reject the request when the document is not
     * fullscreen or when the gesture has already expired.
     */
    public lockKeyboard(codes?: readonly string[]): Promise<boolean> {
        return this.input?.lockKeyboard(codes) ?? Promise.resolve(false);
    }

    /**
     * Releases Keyboard Lock without stopping input capture.
     */
    public unlockKeyboard(): void {
        this.input?.unlockKeyboard();
    }

    public close(): void {
        if (this.closed) {
            return;
        }

        this.closed = true;
        this.hostCursorSubscription.dispose();
        this.pointerLockSubscription.dispose();
        this.detachInput();

        Logger.debug("input", "closing input controller");
    }

    private setHostCursorVisible(visible: boolean): void {
        if (this.closed || this.hostCursorVisibleValue === visible) {
            return;
        }

        this.hostCursorVisibleValue = visible;
        this.input?.setHostCursorVisible(visible);
        this.emit("hostcursorchange", visible);
        this.applyHostCursorVisibility();

        Logger.debug("input", "host cursor visibility changed", {
            visible,
        });
    }

    private syncInput(): void {
        if (
            !this.controlEnabled ||
            !this.inputElement ||
            this.input ||
            this.inputCleanup ||
            this.closed
        ) {
            return;
        }

        this.inputCleanup = this.transport.subscribeInputChannelState((state) => {
            if (state === "open") {
                this.startInput();
            } else if (state === "closed") {
                this.stopInput();

                if (this.controlEnabled) {
                    this.controlEnabled = false;
                    this.emit("controlchange", false);

                    Logger.info("input", "remote control disabled because channel closed");
                }
            }
        });
    }

    private startInput(): void {
        const element = this.inputElement;
        if (!this.controlEnabled || !element || this.input || this.closed) {
            return;
        }

        const input = new InputController({
            ...this.inputOptions,
            element,
            send: (message) => this.transport.sendInput(message),
        });

        input.start();
        this.input = input;
        input.setHostCursorVisible(this.hostCursorVisibleValue);
        void input.lockKeyboard();
        this.applyHostCursorVisibility();

        Logger.debug("input", "remote input capture started", {
            hostCursorVisible: this.hostCursorVisibleValue,
            absolutePointer: this.hostCursorVisibleValue,
        });
    }

    private applyHostCursorVisibility(): void {
        if (!this.controlEnabled || !this.input) {
            return;
        }

        if (this.hostCursorVisibleValue) {
            this.input.setPointerLockOnClick(false);
            if (document.pointerLockElement === this.inputElement) {
                document.exitPointerLock();
            }

            return;
        }

        this.input.setPointerLockOnClick(this.inputOptions.pointerLockOnClick ?? true);
        if (document.pointerLockElement === this.inputElement) {
            return;
        }

        void this.input.requestPointerLock().catch((error: unknown) => {
            this.setPointerCaptured(false);

            Logger.debug("input", "Pointer Lock request was rejected", {
                error,
            });
        });
    }

    private stopInput(): void {
        const hadInput = this.input !== undefined;
        this.inputCleanup?.dispose();
        this.inputCleanup = undefined;
        this.input?.unlockKeyboard();
        this.input?.stop();
        this.input = undefined;

        if (document.pointerLockElement === this.inputElement) {
            document.exitPointerLock();
        }

        if (hadInput) {
            Logger.debug("input", "remote input capture stopped");
        }

        this.setPointerCaptured(false);
    }

    private setPointerCaptured(captured: boolean): void {
        if (this.pointerCaptured === captured) {
            return;
        }

        this.pointerCaptured = captured;
        this.emit("pointercapturechange", captured);

        Logger.debug("input", "pointer capture state changed", {
            captured,
        });
    }
}
