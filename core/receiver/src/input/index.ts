/**
 * Public input subpath.
 *
 * Exposes DOM input capture and the message format accepted by the native input
 * worker. Keyboard, mouse, pointer-lock, and scan-code implementations remain
 * private package details.
 */
export { InputController } from "./controller";

/**
 * Pointer visibility reported by the host.
 */
export interface HostCursorState {
    /**
     * Latest cursor visibility reported by the agent.
     *
     * The value can be stale while the agent-to-browser channel is not
     * receiving updates.
     */
    visible: boolean;
}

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
 * One keyboard transition delivered to the agent.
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
 *
 * Visible host cursors use absolute `0..65535` capture coordinates. Hidden
 * host cursors use relative movement so interactive applications can consume
 * raw mouse deltas.
 */
export type MouseInputEvent =
    | { moveAbsolute: { x: number; y: number } }
    | { moveRelative: { dx: number; dy: number } }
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
 * Visible video geometry and scale from CSS pixels to decoded video pixels.
 */
export interface InputGeometry {
    /**
     * Visible video rectangle in client coordinates, excluding letterboxing.
     */
    area: DOMRect;
    /**
     * Horizontal decoded-pixels-per-CSS-pixel ratio.
     */
    scaleX: number;
    /**
     * Vertical decoded-pixels-per-CSS-pixel ratio.
     */
    scaleY: number;
}

/**
 * DOM element and behavior used by {@link InputController}.
 */
export interface InputControllerOptions {
    /**
     * Element that defines the captured content area.
     */
    element: HTMLElement;
    /**
     * Resolves visible video geometry for absolute normalization and relative
     * movement scaling.
     */
    inputGeometry?: (element: HTMLElement) => InputGeometry;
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
