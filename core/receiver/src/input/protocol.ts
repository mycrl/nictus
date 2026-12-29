import { decode, encode } from "@msgpack/msgpack";

import type { HostCursorState, InputMessage } from "./index";

/**
 * Encodes one browser input action for the native input channel.
 */
export function encodeInputMessage(message: InputMessage): Uint8Array {
    return encode(message);
}

/**
 * Extracts host cursor visibility from a native input-channel message.
 *
 * Unknown messages and malformed payloads are ignored so future native
 * message types remain backward-compatible with this receiver.
 */
export function decodeHostCursorState(message: Uint8Array): HostCursorState | undefined {
    let value: unknown;

    try {
        value = decode(message);
    } catch {
        return undefined;
    }

    if (
        typeof value === "object" &&
        value !== null &&
        "cursor" in value &&
        typeof value.cursor === "object" &&
        value.cursor !== null &&
        "visible" in value.cursor
    ) {
        return typeof value.cursor.visible === "boolean"
            ? { visible: value.cursor.visible }
            : undefined;
    }

    return undefined;
}
