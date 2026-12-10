/**
 * Public input subpath.
 *
 * Exposes DOM input capture and the message format accepted by the native input
 * worker. Keyboard, mouse, pointer-lock, and scan-code implementations remain
 * private package details.
 */
export { InputController } from "./controller";

/**
 * Browser pointer mode used by the application UI.
 */
export type MouseMode = "absolute" | "relative";

/**
 * Direction of a keyboard or mouse-button transition.
 */
export type KeyState = "down" | "up";

/**
 * PC scan code plus the extended-key flag used by Windows.
 */
export interface ScanCodeValue {
    /**
     * Hardware scan code.
     */
    code: number;
    /**
     * Whether the event uses the extended-key prefix.
     */
    extended: boolean;
}

/**
 * Key identity sent to the host.
 *
 * Scan codes preserve physical-key behavior across keyboard layouts. Virtual
 * keys are used as a fallback for uncommon browser keys.
 */
export type InputKey = { virtual: number } | { scan: ScanCodeValue };

/**
 * One keyboard transition delivered to the node.
 */
export interface KeyboardInputEvent {
    /**
     * Physical key identity.
     */
    key: InputKey;
    /**
     * Whether the key was pressed or released.
     */
    state: KeyState;
}

/**
 * Mouse button supported by the remote input protocol.
 */
export type MouseButton = "left" | "right" | "middle" | "x1" | "x2";

/**
 * Pointer movement, button, or wheel transition.
 */
export type MouseInputEvent =
    | { moveRelative: { dx: number; dy: number } }
    | { moveAbsolute: { x: number; y: number } }
    | { button: { button: MouseButton; state: KeyState } }
    | { wheel: { delta: number } }
    | { horizontalWheel: { delta: number } };

/**
 * MessagePack payload accepted by the native input worker.
 */
export type InputMessage = { keyboard: KeyboardInputEvent } | { mouse: MouseInputEvent };

/**
 * Receives one encoded input message.
 */
export type InputMessageSink = (message: Uint8Array) => void;

/**
 * DOM element and behavior used by {@link InputController}.
 */
export interface InputControllerOptions {
    /**
     * Element that defines the captured content area.
     */
    element: HTMLElement;
    /**
     * Resolves the visible video rectangle inside the attached element.
     *
     * WebGPU presentation can letterbox a canvas independently of its CSS
     * bounds. Supplying this callback keeps absolute pointer coordinates
     * aligned with the rendered video.
     */
    contentArea?: (element: HTMLElement) => DOMRect;
    /**
     * Sends one encoded message to the active input transport.
     */
    send: InputMessageSink;
    /**
     * Whether handled browser events should call `preventDefault`.
     */
    preventDefault?: boolean;
    /**
     * Whether clicking the element should request pointer lock.
     */
    pointerLockOnClick?: boolean;
}
