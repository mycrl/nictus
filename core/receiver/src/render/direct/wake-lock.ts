import { EventEmitter, type EventSubscription } from "../../events";
import { Logger } from "../../logging";

/**
 * Keeps the display awake while the WebGPU renderer is presenting video.
 *
 * Browsers release screen wake locks when a document becomes hidden. This
 * controller retains the requested playback state and asks for another lock
 * when the document becomes visible again.
 */
export class ScreenWakeLockController {
    private readonly visibilitySubscription: EventSubscription;
    private sentinel?: WakeLockSentinel;
    private sentinelSubscription?: EventSubscription;
    private pendingRequest?: Promise<void>;
    private active = false;
    private unsupportedLogged = false;
    private failureLogged = false;
    private closed = false;

    public constructor() {
        this.visibilitySubscription = new EventEmitter(document).on({
            visibilitychange: () => {
                if (document.visibilityState === "visible") {
                    this.request();
                } else {
                    void this.release();
                }
            },
        }).visibilitychange;
    }

    /**
     * Updates whether canvas playback currently needs the display to stay on.
     *
     * Repeated calls with the same state are ignored. Applying the state is
     * best effort because Wake Lock support and policy enforcement vary across
     * browsers.
     */
    public setActive(active: boolean): void {
        if (this.active === active) {
            return;
        }

        this.active = active;
        if (active) {
            this.request();
        } else {
            void this.release();
        }
    }

    /**
     * Stops observing visibility changes and releases any acquired lock.
     */
    public async close(): Promise<void> {
        if (this.closed) {
            return;
        }

        this.closed = true;
        this.active = false;
        this.visibilitySubscription.dispose();
        this.sentinelSubscription?.dispose();
        this.sentinelSubscription = undefined;
        await this.release();
    }

    private request(): void {
        if (
            this.closed ||
            !this.active ||
            document.visibilityState !== "visible" ||
            this.pendingRequest ||
            (this.sentinel && !this.sentinel.released)
        ) {
            return;
        }

        const wakeLock = navigator.wakeLock as WakeLock | undefined;
        if (!wakeLock) {
            if (!this.unsupportedLogged) {
                this.unsupportedLogged = true;

                Logger.debug("wake-lock", "screen Wake Lock is not available");
            }

            return;
        }

        this.pendingRequest = this.requestLock(wakeLock);
        void this.pendingRequest.finally(() => {
            this.pendingRequest = undefined;
        });
    }

    private async requestLock(wakeLock: WakeLock): Promise<void> {
        try {
            const sentinel = await wakeLock.request("screen");
            if (!this.active || this.closed || document.visibilityState !== "visible") {
                await sentinel.release();

                return;
            }

            this.sentinelSubscription = new EventEmitter(sentinel).on({
                release: {
                    listener: () => {
                        this.sentinel = undefined;
                    },
                    once: true,
                },
            }).release;

            this.sentinel = sentinel;

            Logger.info("wake-lock", "screen Wake Lock acquired");
        } catch (error) {
            // Wake Lock is an optional enhancement. Playback and session
            // shutdown must continue when the browser or platform rejects it.
            if (!this.failureLogged) {
                this.failureLogged = true;

                Logger.warn("wake-lock", "screen Wake Lock request failed", {
                    error,
                });
            }
        }
    }

    private async release(): Promise<void> {
        const sentinel = this.sentinel;
        this.sentinel = undefined;
        if (!sentinel || sentinel.released) {
            return;
        }

        this.sentinelSubscription?.dispose();
        this.sentinelSubscription = undefined;
        try {
            await sentinel.release();
            Logger.debug("wake-lock", "screen Wake Lock released");
        } catch {
            // The browser may release the sentinel concurrently while the page
            // is hidden. A failed explicit release needs no further cleanup.
        }
    }
}
