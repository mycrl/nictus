import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useSearchParams } from "react-router-dom";

import {
    VideoEnhancer,
    type CanvasOutputProvider,
    type MediaSession,
    type MediaSessionState,
    type StreamStats,
    type VideoEnhancementState,
} from "@nictus/core";
import type { SessionParams, VideoCodec, VideoSettings } from "@nictus/gateway";
import { LanguageSwitcher } from "../components/LanguageSwitcher";
import { StreamControls } from "../components/StreamControls";
import { StreamStatsOverlay, type StatsMode } from "../components/StreamStats";
import { gatewayClient } from "../services/gateway";

interface StreamRequest {
    params: SessionParams;
    settings: VideoSettings;
}

export default function StreamPage() {
    const { t } = useTranslation();
    const [searchParams] = useSearchParams();
    const requestKey = searchParams.toString();
    const root = useRef<HTMLElement | null>(null);
    const outputContainer = useRef<HTMLDivElement | null>(null);
    const connection = useRef<MediaSession | null>(null);
    const [settings, setSettings] = useState<VideoSettings>();
    const [error, setError] = useState<string>();
    const [stats, setStats] = useState<StreamStats>();
    const [connectionState, setConnectionState] = useState<MediaSessionState>("new");
    const [statsMode, setStatsMode] = useState<StatsMode>("compact");
    const [controlEnabled, setControlEnabled] = useState(false);
    const [hostCursorVisible, setHostCursorVisible] = useState(true);
    const [pointerLockActive, setPointerLockActive] = useState(false);
    const [audioEnabled, setAudioEnabled] = useState(false);
    const [videoEnhancementState, setVideoEnhancementState] =
        useState<VideoEnhancementState>("disabled");
    const [fullscreen, setFullscreen] = useState(false);

    useEffect(() => {
        const request = parseStreamRequest(new URLSearchParams(requestKey));
        const output = outputContainer.current;
        if (!request || !output) {
            setError("stream request is invalid or missing");

            return;
        }

        let active = true;
        let stream: MediaSession | undefined;
        let unsubscribeStats: (() => void) | undefined;
        let handleState: ((event: Event) => void) | undefined;
        let handleHostCursor: ((event: Event) => void) | undefined;
        let handlePointerCapture: ((event: Event) => void) | undefined;
        let handleControl: ((event: Event) => void) | undefined;
        let handleAudioState: ((event: Event) => void) | undefined;
        let handleEnhancementState: ((event: Event) => void) | undefined;
        let handleError: ((event: Event) => void) | undefined;
        let handleClose: (() => void) | undefined;

        const provideOutput: CanvasOutputProvider = () => {
            if (!active) {
                throw new Error("stream session creation was cancelled");
            }

            const canvas = document.createElement("canvas");
            canvas.className = "block h-full w-full bg-black";
            canvas.id = "stream-output";
            output.replaceChildren(canvas);

            return canvas;
        };

        void gatewayClient
            .openSession(
                request.params,
                provideOutput,
                {
                    inputElement: output,
                    asyncFrameProcessors: [new VideoEnhancer()],
                },
            )
            .then((opened) => {
                if (!active) {
                    void opened.close();

                    return;
                }

                stream = opened;
                connection.current = opened;
                setSettings(request.settings);
                setConnectionState(opened.state);
                setAudioEnabled(opened.media.audioEnabled);
                setVideoEnhancementState(opened.media.videoEnhancementState);
                opened.media.setControlEnabled(false);
                setHostCursorVisible(opened.media.hostCursorVisible);
                setPointerLockActive(opened.media.pointerLockActive);

                handleState = (event: Event) => {
                    if (active) {
                        setConnectionState((event as CustomEvent<MediaSessionState>).detail);
                    }
                };

                handleHostCursor = (event: Event) => {
                    if (active) {
                        setHostCursorVisible((event as CustomEvent<boolean>).detail);
                    }
                };

                handlePointerCapture = (event: Event) => {
                    if (active) {
                        setPointerLockActive((event as CustomEvent<boolean>).detail);
                    }
                };

                handleControl = (event: Event) => {
                    if (active) {
                        setControlEnabled((event as CustomEvent<boolean>).detail);
                    }
                };

                handleAudioState = (event: Event) => {
                    if (active) {
                        setAudioEnabled((event as CustomEvent<boolean>).detail);
                    }
                };

                handleEnhancementState = (event: Event) => {
                    if (active) {
                        setVideoEnhancementState(
                            (event as CustomEvent<VideoEnhancementState>).detail,
                        );
                    }
                };

                handleError = (event: Event) => {
                    if (active) {
                        setError(errorMessage((event as CustomEvent<unknown>).detail));
                    }
                };

                handleClose = () => {
                    if (active) {
                        setError((current) => current ?? "session closed");
                    }
                };

                opened.addEventListener("statechange", handleState);
                opened.media.addEventListener("hostcursorchange", handleHostCursor);
                opened.media.addEventListener("pointercapturechange", handlePointerCapture);
                opened.media.addEventListener("controlchange", handleControl);
                opened.media.addEventListener("audiostatechange", handleAudioState);
                opened.media.addEventListener(
                    "enhancementstatechange",
                    handleEnhancementState,
                );
                opened.addEventListener("error", handleError);
                opened.addEventListener("close", handleClose);

                unsubscribeStats = opened.media.subscribeStats(
                    (value) => {
                        if (active) {
                            setStats(value);
                        }
                    },
                    {
                        intervalMs: 1_000,
                    },
                );
            })
            .catch((reason: unknown) => {
                if (active) {
                    output.replaceChildren();
                    setError(errorMessage(reason));
                }
            });

        return () => {
            active = false;
            if (stream) {
                if (handleState) {
                    stream.removeEventListener("statechange", handleState);
                }

                if (handleHostCursor) {
                    stream.media.removeEventListener("hostcursorchange", handleHostCursor);
                }

                if (handlePointerCapture) {
                    stream.media.removeEventListener("pointercapturechange", handlePointerCapture);
                }

                if (handleControl) {
                    stream.media.removeEventListener("controlchange", handleControl);
                }

                if (handleAudioState) {
                    stream.media.removeEventListener("audiostatechange", handleAudioState);
                }

                if (handleEnhancementState) {
                    stream.media.removeEventListener(
                        "enhancementstatechange",
                        handleEnhancementState,
                    );
                }

                if (handleError) {
                    stream.removeEventListener("error", handleError);
                }

                if (handleClose) {
                    stream.removeEventListener("close", handleClose);
                }

                unsubscribeStats?.();
                void stream.close();
            }

            output.replaceChildren();
            connection.current = null;
            setSettings(undefined);
            setStats(undefined);
            setVideoEnhancementState("disabled");
        };
    }, [requestKey]);

    useEffect(() => {
        const update = () => {
            const active = document.fullscreenElement !== null;
            setFullscreen(active);
            if (!active) {
                connection.current?.media.unlockKeyboard();
            }
        };

        document.addEventListener("fullscreenchange", update);

        return () => {
            document.removeEventListener("fullscreenchange", update);
        };
    }, []);

    const toggleControl = () => {
        connection.current?.media.setControlEnabled(!controlEnabled);
    };

    const toggleAudio = async () => {
        const stream = connection.current;
        if (!stream) {
            return;
        }

        try {
            await stream.media.setAudioEnabled(!audioEnabled);
        } catch {
            // Autoplay may require a fresh user activation.
        }

        setAudioEnabled(stream.media.audioEnabled);
    };

    const toggleVideoEnhancement = async () => {
        const stream = connection.current;
        if (!stream) {
            return;
        }

        const enabled = stream.media.videoEnhancementState !== "enabled";
        console.info("[Nictus console] toggling video enhancement", {
            enabled,
            state: stream.media.videoEnhancementState,
        });

        try {
            await stream.media.setVideoEnhancementEnabled(enabled);
        } catch (error) {
            // Enhancement is optional. The media event reports the fallback
            // state while the original video path remains active.
            console.error("Failed to update video enhancement", error);
        }
    };

    const cycleStatsMode = () => {
        setStatsMode((current) =>
            current === "off" ? "compact" : current === "compact" ? "full" : "off",
        );
    };

    const toggleFullscreen = async () => {
        const stream = connection.current;

        try {
            if (document.fullscreenElement) {
                await document.exitFullscreen();
                stream?.media.unlockKeyboard();
            } else {
                const element = root.current;
                if (!element) {
                    return;
                }

                // Request Keyboard Lock before the browser's transient user
                // activation is consumed by the asynchronous fullscreen call.
                const keyboardLock = stream?.media.lockKeyboard() ?? Promise.resolve(false);
                const fullscreen = element.requestFullscreen();
                const [keyboardLockResult, fullscreenResult] = await Promise.allSettled([
                    keyboardLock,
                    fullscreen,
                ]);

                if (fullscreenResult.status === "rejected") {
                    throw fullscreenResult.reason;
                }

                if (keyboardLockResult.status === "fulfilled" && !keyboardLockResult.value) {
                    // Some Chromium versions reject a lock requested immediately
                    // before the fullscreen transition has committed.
                    await stream?.media.lockKeyboard();
                }
            }
        } catch {
            // Fullscreen can be rejected when no user activation is available.
            if (!document.fullscreenElement) {
                connection.current?.media.unlockKeyboard();
            }
        }
    };

    if (error) {
        return (
            <main className='relative flex min-h-screen flex-col items-center justify-center bg-black px-6 font-mono text-zinc-100'>
                <div className='absolute top-4 right-4'>
                    <LanguageSwitcher compact />
                </div>
                <div className='w-full max-w-xl border border-zinc-800 bg-zinc-950 p-6'>
                    <p className='break-words text-sm text-zinc-300'>{error}</p>
                    <Link
                        className='mt-6 inline-flex h-9 items-center bg-zinc-100 px-4 text-xs font-semibold text-black'
                        to='/'
                    >
                        {t("stream.returnRegistry")}
                    </Link>
                </div>
            </main>
        );
    }

    return (
        <main
            className='relative h-screen w-screen overflow-hidden bg-black font-mono text-zinc-100'
            data-connection-state={connectionState}
            data-host-cursor-visible={hostCursorVisible}
            data-pointer-lock-active={pointerLockActive}
            id='stream-main'
            ref={root}
        >
            <div className='absolute inset-0' ref={outputContainer} />

            {!settings && (
                <div className='absolute inset-0 flex items-center justify-center bg-black text-[10px] tracking-[0.2em] text-zinc-600 uppercase'>
                    {t("stream.resolving")}
                </div>
            )}

            {settings && statsMode !== "off" && (
                <StreamStatsOverlay
                    connectionState={connectionState}
                    mode={statsMode}
                    settings={settings}
                    stats={stats}
                />
            )}

            {settings && (
                <StreamControls
                    audioEnabled={audioEnabled}
                    controlEnabled={controlEnabled}
                    fullscreen={fullscreen}
                    hostCursorVisible={hostCursorVisible}
                    onCycleStats={cycleStatsMode}
                    onToggleAudio={() => void toggleAudio()}
                    onToggleControl={toggleControl}
                    onToggleFullscreen={() => void toggleFullscreen()}
                    pointerLockActive={pointerLockActive}
                    statsMode={statsMode}
                    onToggleVideoEnhancement={() => void toggleVideoEnhancement()}
                    videoEnhancementState={videoEnhancementState}
                />
            )}
        </main>
    );
}

function parseStreamRequest(params: URLSearchParams): StreamRequest | undefined {
    const agent = params.get("agent")?.trim();
    const source = params.get("source")?.trim();
    const codec = parseCodec(params.get("codec"));
    const width = parsePositiveInteger(params.get("width"));
    const height = parsePositiveInteger(params.get("height"));
    const fps = parsePositiveInteger(params.get("fps"));
    const bitrateKbps = parsePositiveInteger(params.get("bitrate"));

    if (
        !agent ||
        !source ||
        !codec ||
        width === undefined ||
        height === undefined ||
        fps === undefined ||
        bitrateKbps === undefined
    ) {
        return undefined;
    }

    // Keep the selected bitrate as both the target and the ceiling while
    // allowing congestion control to adapt downward to the quality floor.
    const minBitrateKbps = Math.min(
        bitrateKbps,
        Math.min(4_000, Math.max(1_000, Math.ceil(bitrateKbps / 3))),
    );
    const maxBitrateKbps = bitrateKbps;

    return {
        params: {
            agentId: agent,
            sourceId: source,
            codec,
            resolution: {
                width,
                height,
            },
            frameRate: fps,
            minBitrateKbps,
            bitrateKbps,
            maxBitrateKbps,
        },
        settings: {
            codec,
            resolution: {
                width,
                height,
            },
            fps,
            bitrateKbps,
        },
    };
}

function parseCodec(value: string | null): VideoCodec | undefined {
    return value === "avc" || value === "hevc" || value === "av1" ? value : undefined;
}

function parsePositiveInteger(value: string | null): number | undefined {
    if (value === null || value.trim() === "") {
        return undefined;
    }

    const parsed = Number(value);

    return Number.isSafeInteger(parsed) && parsed > 0 ? parsed : undefined;
}

function errorMessage(error: unknown): string {
    let value = error;

    for (let depth = 0; depth < 8; depth += 1) {
        if (value instanceof Error) {
            value = value.message;
        } else if (
            typeof value === "object" &&
            value !== null &&
            "message" in value &&
            typeof value.message === "string"
        ) {
            value = value.message;
        }

        if (typeof value !== "string") {
            return String(value);
        }

        const text = value.trim();
        const unwrapped = unwrapDebugError(text);
        if (unwrapped !== undefined) {
            value = unwrapped;
            continue;
        }

        let parsed: unknown;
        try {
            parsed = JSON.parse(text);
        } catch {
            return text;
        }

        const message = unwrapRpcError(parsed);
        if (message === undefined) {
            return text;
        }

        value = message;
    }

    return typeof value === "string" ? value : String(value);
}

function unwrapDebugError(text: string): string | undefined {
    const match =
        /^(?:RawMessage|Custom)\(("(?:[^"\\]|\\.)*")\)$/s.exec(text) ??
        /^Io\(RpcIoError \{ kind: "[^"]*", message: ("(?:[^"\\]|\\.)*") \}\)$/s.exec(
            text,
        );
    if (!match) {
        return undefined;
    }

    try {
        return JSON.parse(match[1]) as string;
    } catch {
        return undefined;
    }
}

function unwrapRpcError(value: unknown): string | undefined {
    if (typeof value !== "object" || value === null) {
        return undefined;
    }

    const error = value as Record<string, unknown>;
    if (typeof error.RawMessage === "string") {
        return error.RawMessage;
    }

    if (typeof error.Custom === "string") {
        return error.Custom;
    }

    if (typeof error.Io === "object" && error.Io !== null) {
        const message = (error.Io as Record<string, unknown>).message;
        if (typeof message === "string") {
            return message;
        }
    }

    return undefined;
}
