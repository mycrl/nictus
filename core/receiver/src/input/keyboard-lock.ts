import { Logger } from "../logging";

interface BrowserKeyboard {
    lock(codes?: string[]): Promise<void>;
    unlock(): void;
}

/**
 * Default browser keys captured while remote input is active.
 *
 * These keys otherwise activate browser or page shortcuts. Keyboard Lock keeps
 * them available to the remote-input listeners while the document is
 * fullscreen.
 */
export const DEFAULT_KEYBOARD_LOCK_CODES: readonly string[] = [
    "Escape",
    "Tab",
    "Space",
    "ArrowUp",
    "ArrowDown",
    "ArrowLeft",
    "ArrowRight",
];

/**
 * Owns the optional Keyboard Lock capability.
 *
 * Chromium only captures reserved keys while the document is fullscreen and
 * the lock request can be associated with user activation. The caller should
 * invoke {@link lock} from the user gesture that enters fullscreen. Browsers
 * without the API return `false` instead of making this controller fail.
 */
export class KeyboardLockController {
    private readonly keyboard?: BrowserKeyboard;
    private locked = false;
    private unsupportedLogged = false;

    public constructor() {
        this.keyboard = (navigator as Navigator & { keyboard?: BrowserKeyboard }).keyboard;
    }

    /**
     * Returns whether the browser exposes the Keyboard Lock API.
     */
    public get isSupported(): boolean {
        return this.keyboard !== undefined;
    }

    /**
     * Returns whether the latest lock request succeeded.
     */
    public get isLocked(): boolean {
        return this.locked;
    }

    /**
     * Requests the supplied DOM key codes.
     *
     * Returns `false` when Keyboard Lock is unavailable or rejected. The
     * failure is logged because falling back silently makes the browser's
     * reserved shortcuts appear to be broken.
     */
    public async lock(codes: readonly string[] = DEFAULT_KEYBOARD_LOCK_CODES): Promise<boolean> {
        if (!this.keyboard) {
            if (!this.unsupportedLogged) {
                this.unsupportedLogged = true;

                Logger.warn("input", "Keyboard Lock is not supported by this browser");
            }

            this.locked = false;

            return false;
        }

        try {
            const previouslyLocked = this.locked;
            await this.keyboard.lock([...codes]);
            this.locked = true;

            if (previouslyLocked) {
                Logger.debug("input", "Keyboard Lock remains enabled");
            } else {
                Logger.info("input", "Keyboard Lock enabled", {
                    codes,
                });
            }

            return true;
        } catch (error) {
            this.locked = false;

            Logger.warn("input", "Keyboard Lock request was rejected", {
                codes,
                error,
            });

            return false;
        }
    }

    /**
     * Releases any active Keyboard Lock request.
     */
    public unlock(): void {
        if (!this.keyboard) {
            return;
        }

        const previouslyLocked = this.locked;
        this.keyboard.unlock();
        this.locked = false;

        if (previouslyLocked) {
            Logger.debug("input", "Keyboard Lock released");
        }
    }
}
