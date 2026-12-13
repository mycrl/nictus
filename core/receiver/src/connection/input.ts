import {
    InputController,
    type HostCursorState,
    type InputControllerOptions,
} from "../input/index";

/**
 * Browser input behavior applied when an input element is attached.
 *
 * The element and send callback are supplied by the connection itself.
 */
export type StreamingInputOptions = Omit<InputControllerOptions, "element" | "send">;

interface StreamingInputTransport {
    sendInput(message: Uint8Array): boolean;
    subscribeInputChannelState(listener: (state: RTCDataChannelState) => void): () => void;
    subscribeHostCursorState(listener: (state: HostCursorState) => void): () => void;
}

/**
 * Coordinates browser input with host pointer visibility and channel lifecycle.
 *
 * Input capture starts only when control is enabled, an element is attached,
 * and the data channel is open. Pointer Lock follows the latest host cursor
 * visibility. Visible cursors use absolute positions; hidden cursors use raw
 * relative movement through Pointer Lock.
 */
export class ConnectionInputController extends EventTarget {
    private input?: InputController;
    private inputElement?: HTMLElement;
    private inputOptions: StreamingInputOptions;
    private inputCleanup?: () => void;
    private hostCursorCleanup?: () => void;
    private controlEnabled = false;
    private hostCursorVisibleValue = true;
    private pointerCaptured = false;
    private closed = false;

    public constructor(
        private readonly transport: StreamingInputTransport,
        options: StreamingInputOptions = {},
    ) {
        super();
        this.inputOptions = options;
        this.hostCursorCleanup = transport.subscribeHostCursorState((state) => {
            this.setHostCursorVisible(state.visible);
        });

        document.addEventListener("pointerlockchange", this.handlePointerLockChange);
    }

    public get isControlEnabled(): boolean {
        return this.controlEnabled;
    }

    /**
     * Returns whether Windows currently reports its native cursor as visible.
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
    }

    public detachInput(): void {
        this.stopInput();
        this.inputElement = undefined;
    }

    public setControlEnabled(enabled: boolean): void {
        if (this.closed || this.controlEnabled === enabled) {
            return;
        }

        this.controlEnabled = enabled;
        this.dispatchEvent(
            new CustomEvent<boolean>("controlchange", {
                detail: enabled,
            }),
        );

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
        document.removeEventListener("pointerlockchange", this.handlePointerLockChange);
        this.hostCursorCleanup?.();
        this.hostCursorCleanup = undefined;
        this.detachInput();
    }

    private setHostCursorVisible(visible: boolean): void {
        if (this.closed || this.hostCursorVisibleValue === visible) {
            return;
        }

        this.hostCursorVisibleValue = visible;
        this.input?.setHostCursorVisible(visible);
        this.dispatchEvent(
            new CustomEvent<boolean>("hostcursorchange", {
                detail: visible,
            }),
        );

        this.applyHostCursorVisibility();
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
                this.disableControl();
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
            send: (message) => {
                this.transport.sendInput(message);
            },
        });

        input.start();
        this.input = input;
        input.setHostCursorVisible(this.hostCursorVisibleValue);
        void input.lockKeyboard();

        this.applyHostCursorVisibility();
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

        void this.input.requestPointerLock().catch(() => {
            this.setPointerCaptured(false);
        });
    }

    private stopInput(): void {
        this.inputCleanup?.();
        this.inputCleanup = undefined;
        this.input?.unlockKeyboard();
        this.input?.stop();
        this.input = undefined;

        if (document.pointerLockElement === this.inputElement) {
            document.exitPointerLock();
        }

        this.setPointerCaptured(false);
    }

    private disableControl(): void {
        if (!this.controlEnabled) {
            return;
        }

        this.controlEnabled = false;
        this.dispatchEvent(
            new CustomEvent<boolean>("controlchange", {
                detail: false,
            }),
        );
    }

    private setPointerCaptured(captured: boolean): void {
        if (this.pointerCaptured === captured) {
            return;
        }

        this.pointerCaptured = captured;
        this.dispatchEvent(
            new CustomEvent<boolean>("pointercapturechange", {
                detail: captured,
            }),
        );
    }

    private readonly handlePointerLockChange = (): void => {
        const captured = document.pointerLockElement === this.inputElement;
        this.setPointerCaptured(captured);

        if (captured && this.hostCursorVisibleValue) {
            document.exitPointerLock();
        }
    };
}
