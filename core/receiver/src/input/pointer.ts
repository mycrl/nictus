interface PointerLockOptions {
    unadjustedMovement?: boolean;
}

/**
 * Encapsulates browser pointer-lock capability differences.
 *
 * The class performs no input-state tracking. Consumers remain responsible for
 * releasing remote keys and buttons when lock is lost.
 */
export class PointerLockController {
    private pointerLockOnClick: boolean;

    public constructor(
        private readonly element: HTMLElement,
        pointerLockOnClick: boolean,
    ) {
        this.pointerLockOnClick = pointerLockOnClick;
    }

    /**
     * Enables or disables pointer lock requests triggered by clicking the
     * attached element.
     */
    public setPointerLockOnClick(enabled: boolean): void {
        this.pointerLockOnClick = enabled;
    }

    /**
     * Requests pointer lock when click-to-lock is enabled.
     */
    public handleClick(): void {
        if (this.pointerLockOnClick) {
            void this.requestPointerLock().catch(() => {});
        }
    }

    /**
     * Requests pointer lock with unadjusted movement, then retries with the
     * no-options call shape if the first request rejects, including on browsers
     * that do not accept the options object. A permission or user-activation
     * rejection may reject the fallback as well.
     */
    public async requestPointerLock(): Promise<void> {
        const request = (
            this.element.requestPointerLock as unknown as (
                options?: PointerLockOptions,
            ) => Promise<void>
        ).bind(this.element);

        try {
            await request({
                unadjustedMovement: true,
            });
        } catch {
            await request();
        }
    }

    /**
     * Releases pointer lock owned by this element.
     */
    public release(): void {
        if (document.pointerLockElement === this.element) {
            document.exitPointerLock();
        }
    }
}
