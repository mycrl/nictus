import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useSearchParams } from "react-router-dom";

import {
    type MediaSession,
    type MediaSessionState,
    type RenderBackend,
    type StreamStats,
    type VideoCodec,
    type VideoOutputKind,
    type VideoSettings,
} from "@nictus/core";
import type { MouseMode } from "@nictus/core/input";

import { LanguageSwitcher } from "../components/LanguageSwitcher";
import { StreamControls } from "../components/StreamControls";
import { StreamStatsOverlay, type StatsMode } from "../components/StreamStats";
import { gatewayClient } from "../services/gateway";

interface StreamRequest {
    agent: string;
    renderBackend: RenderBackend;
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
    const [mouseMode, setMouseMode] = useState<MouseMode>("absolute");
    const [audioEnabled, setAudioEnabled] = useState(false);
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
        let handleMouseMode: ((event: Event) => void) | undefined;
        let handleControl: ((event: Event) => void) | undefined;
        let handleAudioState: ((event: Event) => void) | undefined;
        let handleError: ((event: Event) => void) | undefined;
        let handleClose: (() => void) | undefined;

        const provideOutput = (kind: VideoOutputKind) => {
            if (!active) {
                throw new Error("stream session creation was cancelled");
            }

            if (kind === "webgpu") {
                const canvas = document.createElement("canvas");
                canvas.className = "block h-full w-full bg-black";
                canvas.id = "stream-output";
                output.replaceChildren(canvas);

                return canvas;
            }

            const video = document.createElement("video");
            video.className = "h-full w-full bg-black object-contain";
            video.id = "stream-output";
            video.autoplay = true;
            video.playsInline = true;
            video.muted = true;
            output.replaceChildren(video);

            return video;
        };

        void gatewayClient
            .openSession(
                {
                    agent: request.agent,
                    settings: request.settings,
                },
                provideOutput,
                {
                    inputElement: output,
                    renderBackend: request.renderBackend,
                },
            )
            .then((opened) => {
                if (!active) {
                    void opened.close();

                    return;
                }

                stream = opened;
                connection.current = opened;
                setSettings(opened.session.settings);
                setConnectionState(opened.state);
                setAudioEnabled(opened.media.audioEnabled);
                opened.media.setControlEnabled(false);
                opened.media.setMouseMode("absolute");

                handleState = (event: Event) => {
                    if (active) {
                        setConnectionState((event as CustomEvent<MediaSessionState>).detail);
                    }
                };

                handleMouseMode = (event: Event) => {
                    if (active) {
                        setMouseMode((event as CustomEvent<MouseMode>).detail);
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

                handleError = (event: Event) => {
                    if (active) {
                        const reason = (event as CustomEvent<Error>).detail;
                        setError(reason.message);
                    }
                };

                handleClose = () => {
                    if (active) {
                        setError((current) => current ?? "session closed");
                    }
                };

                opened.addEventListener("statechange", handleState);
                opened.media.addEventListener("mousemodechange", handleMouseMode);
                opened.media.addEventListener("controlchange", handleControl);
                opened.media.addEventListener("audiostatechange", handleAudioState);
                opened.addEventListener("error", handleError);
                opened.addEventListener("close", handleClose);

                unsubscribeStats = opened.media.subscribeStats((value) => {
                    if (active) {
                        setStats(value);
                    }
                });
            })
            .catch((reason: unknown) => {
                if (active) {
                    output.replaceChildren();
                    setError(reason instanceof Error ? reason.message : String(reason));
                }
            });

        return () => {
            active = false;
            if (stream) {
                if (handleState) {
                    stream.removeEventListener("statechange", handleState);
                }

                if (handleMouseMode) {
                    stream.media.removeEventListener("mousemodechange", handleMouseMode);
                }

                if (handleControl) {
                    stream.media.removeEventListener("controlchange", handleControl);
                }

                if (handleAudioState) {
                    stream.media.removeEventListener("audiostatechange", handleAudioState);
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
        };
    }, [requestKey]);

    useEffect(() => {
        const update = () => setFullscreen(document.fullscreenElement !== null);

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

    const toggleMouseMode = () => {
        const next = mouseMode === "absolute" ? "relative" : "absolute";
        if (next === "relative" && !controlEnabled) {
            connection.current?.media.setControlEnabled(true);
        }

        connection.current?.media.setMouseMode(next);
    };

    const cycleStatsMode = () => {
        setStatsMode((current) =>
            current === "off" ? "compact" : current === "compact" ? "full" : "off",
        );
    };

    const toggleFullscreen = async () => {
        try {
            if (document.fullscreenElement) {
                await document.exitFullscreen();
            } else {
                await root.current?.requestFullscreen();
            }
        } catch {
            // Fullscreen can be rejected when no user activation is available.
        }
    };

    if (error) {
        return (
            <main className='relative flex min-h-screen flex-col items-center justify-center bg-black px-6 font-mono text-zinc-100'>
                <div className='absolute top-4 right-4'>
                    <LanguageSwitcher compact />
                </div>
                <div className='w-full max-w-xl border border-zinc-800 bg-zinc-950 p-6'>
                    <div className='text-[10px] font-bold tracking-[0.2em] text-rose-400 uppercase'>
                        {t("stream.sessionFailure")}
                    </div>
                    <h1 className='mt-3 text-2xl font-semibold'>{t("stream.unable")}</h1>
                    <p className='mt-3 text-sm text-zinc-500'>{error}</p>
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
                    mouseMode={mouseMode}
                    onCycleStats={cycleStatsMode}
                    onToggleAudio={() => void toggleAudio()}
                    onToggleControl={toggleControl}
                    onToggleFullscreen={() => void toggleFullscreen()}
                    onToggleMouseMode={toggleMouseMode}
                    statsMode={statsMode}
                />
            )}
        </main>
    );
}

function parseStreamRequest(params: URLSearchParams): StreamRequest | undefined {
    const agent = params.get("agent")?.trim();
    const codec = parseCodec(params.get("codec"));
    const width = parsePositiveInteger(params.get("width"));
    const height = parsePositiveInteger(params.get("height"));
    const fps = parsePositiveInteger(params.get("fps"));
    const bitrateKbps = parsePositiveInteger(params.get("bitrate"));
    const renderBackend = parseRenderBackend(params.get("renderer"));

    if (
        !agent ||
        !codec ||
        !renderBackend ||
        width === undefined ||
        height === undefined ||
        fps === undefined ||
        bitrateKbps === undefined
    ) {
        return undefined;
    }

    return {
        agent,
        renderBackend,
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

function parseRenderBackend(value: string | null): RenderBackend | undefined {
    if (value === null) {
        return "auto";
    }

    return value === "auto" || value === "webgpu" || value === "video" ? value : undefined;
}

function parseCodec(value: string | null): VideoCodec | undefined {
    return value === "h264" || value === "hevc" || value === "av1" ? value : undefined;
}

function parsePositiveInteger(value: string | null): number | undefined {
    if (value === null || value.trim() === "") {
        return undefined;
    }

    const parsed = Number(value);

    return Number.isSafeInteger(parsed) && parsed > 0 ? parsed : undefined;
}
