/**
 * Keeps the display awake while the WebGPU renderer is presenting video.
 *
 * Native video playback already participates in browser media power
 * management. Canvas presentation does not, so this controller is used only by
 * the WebGPU output path.
 *
 * Browsers release screen wake locks when a document becomes hidden. This
 * controller retains the requested playback state and asks for another lock
 * when the document becomes visible again.
 */
export class ScreenWakeLockController {
    private sentinel?: WakeLockSentinel;
    private pendingRequest?: Promise<void>;
    private active = false;
    private closed = false;

    public constructor() {
        document.addEventListener("visibilitychange", this.handleVisibilityChange);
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
        document.removeEventListener("visibilitychange", this.handleVisibilityChange);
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

            sentinel.addEventListener("release", this.handleRelease, { once: true });
            this.sentinel = sentinel;
        } catch {
            // Wake Lock is an optional enhancement. Playback and session
            // shutdown must continue when the browser or platform rejects it.
        }
    }

    private async release(): Promise<void> {
        const sentinel = this.sentinel;
        this.sentinel = undefined;
        if (!sentinel || sentinel.released) {
            return;
        }

        sentinel.removeEventListener("release", this.handleRelease);
        try {
            await sentinel.release();
        } catch {
            // The browser may release the sentinel concurrently while the page
            // is hidden. A failed explicit release needs no further cleanup.
        }
    }

    private readonly handleRelease = (): void => {
        this.sentinel = undefined;
    };

    private readonly handleVisibilityChange = (): void => {
        if (document.visibilityState === "visible") {
            this.request();
        } else {
            void this.release();
        }
    };
}
