import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useParams } from "react-router-dom";

import {
    type MediaSession,
    type MediaSessionState,
    type StreamStats,
    type VideoSettings,
} from "@nictus/core";
import type { MouseMode } from "@nictus/core/input";

import { LanguageSwitcher } from "../components/LanguageSwitcher";
import { StreamControls } from "../components/StreamControls";
import { StreamStatsOverlay, type StatsMode } from "../components/StreamStats";
import { gatewayClient } from "../services/gateway";

export default function StreamPage() {
    const { t } = useTranslation();
    const { sessionId } = useParams();
    const root = useRef<HTMLElement | null>(null);
    const player = useRef<HTMLVideoElement | null>(null);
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
        if (!sessionId) {
            return;
        }

        const stream = gatewayClient.getSession(sessionId);
        const element = player.current;

        if (!stream || !element) {
            setError(`session ${sessionId} is not available in this page`);

            return;
        }

        let active = true;
        connection.current = stream;
        setSettings(stream.session.settings);
        setConnectionState(stream.state);
        element.srcObject = stream.media.stream;
        element.muted = true;
        void element.play().catch(() => {});
        stream.media.attachInput(element);
        stream.media.setControlEnabled(false);
        stream.media.setMouseMode("absolute");

        const handleState = (event: Event) => {
            if (active) {
                setConnectionState(
                    (event as CustomEvent<MediaSessionState>).detail,
                );
            }
        };
        const handleMouseMode = (event: Event) => {
            if (active) {
                setMouseMode((event as CustomEvent<MouseMode>).detail);
            }
        };
        const handleControl = (event: Event) => {
            if (active) {
                setControlEnabled((event as CustomEvent<boolean>).detail);
            }
        };
        const handleClose = () => {
            if (active) {
                setError("session closed");
            }
        };
        stream.addEventListener("statechange", handleState);
        stream.media.addEventListener("mousemodechange", handleMouseMode);
        stream.media.addEventListener("controlchange", handleControl);
        stream.addEventListener("close", handleClose);

        const unsubscribeStats = stream.media.subscribeStats((value) => {
            if (active) {
                setStats(value);
            }
        });

        return () => {
            active = false;
            stream.removeEventListener("statechange", handleState);
            stream.media.removeEventListener("mousemodechange", handleMouseMode);
            stream.media.removeEventListener("controlchange", handleControl);
            stream.removeEventListener("close", handleClose);
            unsubscribeStats();
            element.srcObject = null;
            connection.current = null;
            setSettings(undefined);
            setStats(undefined);
            void stream.close();
        };
    }, [sessionId]);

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

    const toggleAudio = () => {
        const element = player.current;
        if (!element) {
            return;
        }

        const enabled = !audioEnabled;
        element.muted = !enabled;
        setAudioEnabled(enabled);
        if (enabled) {
            void element.play().catch(() => {});
        }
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
            ref={root}
        >
            <video
                className='h-full w-full object-contain'
                ref={player}
                autoPlay
                playsInline
                muted
            />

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
                    onToggleAudio={toggleAudio}
                    onToggleControl={toggleControl}
                    onToggleFullscreen={() => void toggleFullscreen()}
                    onToggleMouseMode={toggleMouseMode}
                    statsMode={statsMode}
                />
            )}
        </main>
    );
}
