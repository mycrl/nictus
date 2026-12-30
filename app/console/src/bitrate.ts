export function formatBitrateMegabytesPerSecond(kbps?: number): string {
    if (!kbps || kbps <= 0) {
        return "--";
    }

    return `${Number((kbps / 8_000).toFixed(3))} MB/s`;
}
