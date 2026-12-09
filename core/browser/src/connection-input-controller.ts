import {
    InputController,
    type InputControllerOptions,
    type MouseMode,
} from "./input/index.js";

/**
 * Browser input behavior applied when an input element is attached.
 *
 * The element and send callback are supplied by the connection itself.
 */
export type StreamingInputOptions = Omit<InputControllerOptions, "element" | "send">;

interface StreamingInputTransport {
    sendInput(message: Uint8Array): boolean;
    subscribeInputChannelState(
        listener: (state: RTCDataChannelState) => void,
    ): () => void;
}

/**
 * Coordinates browser input with the lifecycle of the WebRTC input channel.
 *
 * Input capture starts only when all three conditions are true:
 * control is enabled, an element is attached, and the data channel is open.
 */
export class ConnectionInputController extends EventTarget {
    private input?: InputController;
    private inputElement?: HTMLElement;
    private inputOptions: StreamingInputOptions;
    private inputCleanup?: () => void;
    private controlEnabled = false;
    private mouseMode: MouseMode = "absolute";
    private closed = false;

    public constructor(
        private readonly transport: StreamingInputTransport,
        options: StreamingInputOptions = {},
    ) {
        super();
        this.inputOptions = options;

        // Pointer-lock loss is global browser state, not a media event. Keeping
        // the listener here prevents MediaSession from owning input details.
        document.addEventListener("pointerlockchange", this.handlePointerLockChange);
    }

    public get isControlEnabled(): boolean {
        return this.controlEnabled;
    }

    public get requestedMouseMode(): MouseMode {
        return this.mouseMode;
    }

    public attachInput(
        element: HTMLElement,
        options: StreamingInputOptions = this.inputOptions,
    ): void {
        // Replacing an element always tears down the previous capture session.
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

    public setMouseMode(mode: MouseMode): void {
        if (this.closed || this.mouseMode === mode) {
            return;
        }

        this.mouseMode = mode;
        this.dispatchEvent(
            new CustomEvent<MouseMode>("mousemodechange", {
                detail: mode,
            }),
        );

        if (mode === "relative") {
            if (this.controlEnabled) {
                void this.input?.requestPointerLock();
            }
        } else if (document.pointerLockElement === this.inputElement) {
            document.exitPointerLock();
        }
    }

    public close(): void {
        if (this.closed) {
            return;
        }

        this.closed = true;
        document.removeEventListener("pointerlockchange", this.handlePointerLockChange);
        this.detachInput();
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

        // Subscribe instead of polling `readyState`; the transport can emit the
        // current state immediately and future transitions from one method.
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
        if (
            !this.controlEnabled ||
            !element ||
            this.input ||
            this.closed
        ) {
            return;
        }

        const input = new InputController({
            ...this.inputOptions,
            element,
            send: (message) => {
                this.transport.sendInput(message);
            },
        });

        // Keyboard Lock captures keys such as Escape and Tab that the browser
        // otherwise intercepts before the remote session can use them.
        input.start();
        this.input = input;
        void input.lockKeyboard([
            "Escape",
            "Tab",
            "Space",
            "ArrowUp",
            "ArrowDown",
            "ArrowLeft",
            "ArrowRight",
        ]);

        if (this.mouseMode === "relative") {
            void input.requestPointerLock();
        }
    }

    private stopInput(): void {
        // Cancel the state subscription first so the close callback cannot
        // recursively stop the same input controller.
        this.inputCleanup?.();
        this.inputCleanup = undefined;
        this.input?.stop();
        this.input = undefined;

        if (document.pointerLockElement === this.inputElement) {
            document.exitPointerLock();
        }
    }

    private disableControl(): void {
        // A closed input channel means remote control is no longer possible.
        // Reflect that through the same public event used by explicit disabling.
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

    private readonly handlePointerLockChange = (): void => {
        if (document.pointerLockElement === this.inputElement || this.mouseMode !== "relative") {
            return;
        }

        this.setMouseMode("absolute");
    };
}
