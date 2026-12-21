/**
 * Minimum severity emitted by the browser receiver.
 *
 * Levels are ordered from least to most verbose:
 * `silent`, `error`, `warn`, `info`, and `debug`.
 */
export type LogLevel = "silent" | "error" | "warn" | "info" | "debug";

const LOG_PRIORITY: Readonly<Record<LogLevel, number>> = {
    silent: 0,
    error: 1,
    warn: 2,
    info: 3,
    debug: 4,
};

/**
 * Console-backed logger shared by every receiver collaborator.
 *
 * The class centralizes level filtering, prefixes, and severity mapping so
 * modules do not call `console` directly. It intentionally has no network,
 * transport, or storage dependency.
 *
 * ```ts
 * import { Logger } from "@nictus/core";
 *
 * const previous = Logger.level;
 * Logger.setLevel("debug");
 * Logger.setLevel(previous);
 * ```
 */
export class Logger {
    private static levelValue: LogLevel = "info";

    /**
     * Returns the current minimum severity.
     */
    public static get level(): LogLevel {
        return Logger.levelValue;
    }

    /**
     * Changes the minimum severity emitted by all receiver modules.
     */
    public static setLevel(level: LogLevel): void {
        if (!Object.hasOwn(LOG_PRIORITY, level)) {
            throw new TypeError(`unsupported receiver log level: ${String(level)}`);
        }

        Logger.levelValue = level;
    }

    /**
     * Writes diagnostic details used while investigating media or GPU issues.
     */
    public static debug(
        scope: string,
        message: string,
        details?: Readonly<Record<string, unknown>>,
    ): void {
        Logger.write("debug", scope, message, details);
    }

    /**
     * Writes a normal lifecycle or state-transition message.
     */
    public static info(
        scope: string,
        message: string,
        details?: Readonly<Record<string, unknown>>,
    ): void {
        Logger.write("info", scope, message, details);
    }

    /**
     * Writes a recoverable problem or an optional capability fallback.
     */
    public static warn(
        scope: string,
        message: string,
        details?: Readonly<Record<string, unknown>>,
    ): void {
        Logger.write("warn", scope, message, details);
    }

    /**
     * Writes a failure that prevents an operation from completing.
     */
    public static error(
        scope: string,
        message: string,
        details?: Readonly<Record<string, unknown>>,
    ): void {
        Logger.write("error", scope, message, details);
    }

    private static write(
        level: Exclude<LogLevel, "silent">,
        scope: string,
        message: string,
        details?: Readonly<Record<string, unknown>>,
    ): void {
        if (LOG_PRIORITY[level] > LOG_PRIORITY[Logger.levelValue]) {
            return;
        }

        const line = `[Nictus receiver:${scope}] ${message}`;
        try {
            switch (level) {
                case "debug":
                    if (details) {
                        console.debug(line, details);
                    } else {
                        console.debug(line);
                    }

                    break;
                case "info":
                    if (details) {
                        console.info(line, details);
                    } else {
                        console.info(line);
                    }

                    break;
                case "warn":
                    if (details) {
                        console.warn(line, details);
                    } else {
                        console.warn(line);
                    }

                    break;
                case "error":
                    if (details) {
                        console.error(line, details);
                    } else {
                        console.error(line);
                    }

                    break;
            }
        } catch {
            // A host-patched console must never break media, input, or render flow.
        }
    }
}
