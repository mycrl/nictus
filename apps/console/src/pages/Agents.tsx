import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router-dom";

import {
    type Agent,
    type AgentEvent,
    type SessionInfo,
    type VideoCodec,
    type VideoResolution,
    type VideoSettings,
} from "@nictus/gateway";
import type { RenderBackend } from "@nictus/core";
import { LanguageSwitcher } from "../components/LanguageSwitcher";
import { gatewayClient } from "../services/gateway";

const fieldClass =
    "h-8 min-w-0 border border-zinc-800 bg-zinc-950 px-2 font-mono text-[11px] text-zinc-200 outline-none transition-colors focus:border-amber-400 disabled:cursor-not-allowed disabled:text-zinc-600";

export default function AgentsPage() {
    const { i18n, t } = useTranslation();
    const navigate = useNavigate();
    const [agents, setAgents] = useState<Agent[]>([]);
    const [sessions, setSessions] = useState<SessionInfo[]>([]);
    const [error, setError] = useState<string>();
    const [loaded, setLoaded] = useState(false);
    const [lastSync, setLastSync] = useState<Date>();
    const [snapshots, setSnapshots] = useState<Map<string, string>>(new Map());
    const objectUrls = useRef(new Map<string, string>());

    useEffect(() => {
        let active = true;

        const applyAgents = (next: Agent[]) => {
            const ids = new Set(next.map((agent) => agent.id));

            for (const [id, url] of objectUrls.current) {
                if (!ids.has(id)) {
                    URL.revokeObjectURL(url);
                    objectUrls.current.delete(id);
                }
            }

            setAgents(next);
            setSnapshots(new Map(objectUrls.current));
        };

        const refreshSnapshot = async (agentId: string) => {
            try {
                const snapshot = await gatewayClient.getSnapshot(agentId);
                if (!active || !snapshot) {
                    return;
                }

                const previous = objectUrls.current.get(agentId);
                const url = URL.createObjectURL(
                    new Blob([snapshot.buffer as ArrayBuffer], {
                        type: snapshotMime(snapshot),
                    }),
                );

                objectUrls.current.set(agentId, url);
                if (previous) {
                    URL.revokeObjectURL(previous);
                }

                setSnapshots(new Map(objectUrls.current));
            } catch {
                // The agent may disappear while its snapshot is being fetched.
            }
        };

        const handle = (event: AgentEvent) => {
            if (!active) {
                return;
            }

            setLastSync(new Date());
            setError(undefined);
            setLoaded(true);

            if (event.kind === "agentList") {
                applyAgents(event.value.agents);

                for (const agent of event.value.agents) {
                    void refreshSnapshot(agent.id);
                }
            } else if (event.kind === "agentOnline") {
                setAgents((current) => [
                    ...current.filter((agent) => agent.id !== event.value.agent.id),
                    event.value.agent,
                ]);

                void refreshSnapshot(event.value.agent.id);
            } else if (event.kind === "agentUpdated") {
                setAgents((current) =>
                    current.map((agent) =>
                        agent.id === event.value.agent.id ? event.value.agent : agent,
                    ),
                );
            } else if (event.kind === "agentOffline") {
                setAgents((current) => current.filter((agent) => agent.id !== event.value.agent));

                const url = objectUrls.current.get(event.value.agent);
                if (url) {
                    URL.revokeObjectURL(url);
                    objectUrls.current.delete(event.value.agent);
                    setSnapshots(new Map(objectUrls.current));
                }
            } else if (event.kind === "snapshotUpdated") {
                void refreshSnapshot(event.value.agent);
            }
        };
        const unsubscribe = gatewayClient.onAgentsEvent(handle);

        return () => {
            active = false;
            unsubscribe();

            for (const url of objectUrls.current.values()) {
                URL.revokeObjectURL(url);
            }

            objectUrls.current.clear();
        };
    }, []);

    useEffect(() => {
        let active = true;

        void gatewayClient
            .getSessions()
            .then((current) => {
                if (active) {
                    setSessions(current);
                }
            })
            .catch(() => {});

        return () => {
            active = false;
        };
    }, []);

    const connect = (agent: Agent, settings: VideoSettings, renderBackend: RenderBackend) => {
        const request = new URLSearchParams({
            agent: agent.id,
            codec: settings.codec,
            renderer: renderBackend,
            width: settings.resolution.width.toString(),
            height: settings.resolution.height.toString(),
            fps: settings.fps.toString(),
            bitrate: settings.bitrateKbps.toString(),
        });

        setError(undefined);
        navigate(`/stream?${request.toString()}`);
    };

    const syncTime =
        lastSync?.toLocaleTimeString(i18n.resolvedLanguage ?? "en", {
            hour12: false,
        }) ?? "--:--:--";
    const occupiedAgents = new Map(sessions.map((session) => [session.agent, session]));

    return (
        <main className='min-h-screen bg-[#080a0b] font-mono text-zinc-200 selection:bg-amber-400 selection:text-black'>
            <div className='mx-auto flex min-h-screen w-full max-w-7xl flex-col'>
                <header className='flex min-h-14 flex-wrap items-center justify-between gap-3 border-b border-zinc-800 px-4 py-2 sm:px-6'>
                    <div className='flex min-w-0 items-baseline gap-3'>
                        <h1 className='truncate font-sans text-base font-semibold text-zinc-100'>
                            {t("agents.title")}
                        </h1>
                        <span className='text-[11px] text-zinc-500'>
                            {agents.length} {t("agents.metric.agents")}
                        </span>
                        <span className='text-[11px] text-zinc-500'>
                            {sessions.length} {t("agents.metric.sessions")}
                        </span>
                    </div>

                    <div className='flex items-center gap-4 text-[10px] tracking-[0.12em] text-zinc-500 uppercase'>
                        <span className='text-emerald-400'>{t("agents.liveGateway")}</span>
                        <span className='hidden sm:inline'>
                            {t("agents.metric.sync")} {syncTime}
                        </span>
                        <LanguageSwitcher />
                    </div>
                </header>

                {error && (
                    <div className='flex items-center gap-3 border-b border-rose-950 bg-rose-950/20 px-4 py-2 text-xs text-rose-300 sm:px-6'>
                        <span className='text-[10px] font-semibold tracking-widest text-rose-500 uppercase'>
                            {t("agents.error")}
                        </span>
                        <span className='min-w-0 truncate'>{error}</span>
                    </div>
                )}

                <section className='flex-1'>
                    {!loaded ? (
                        <div className='px-4 py-8 text-xs text-zinc-500 sm:px-6'>
                            {t("agents.scanning")}
                        </div>
                    ) : agents.length === 0 && !error ? (
                        <div className='px-4 py-10 sm:px-6'>
                            <div className='text-sm text-zinc-300'>{t("agents.noSystems")}</div>
                            <p className='mt-1 text-xs text-zinc-500'>{t("agents.noLiveAgents")}</p>
                        </div>
                    ) : (
                        <div className='divide-y divide-zinc-800/80'>
                            {agents.map((agent) => (
                                <AgentRow
                                    key={agent.id}
                                    agent={agent}
                                    snapshot={snapshots.get(agent.id)}
                                    session={occupiedAgents.get(agent.id)}
                                    onConnect={connect}
                                />
                            ))}
                        </div>
                    )}
                </section>
            </div>
        </main>
    );
}

function codecName(codec: VideoCodec): string {
    switch (codec) {
        case "av1":
            return "AV1";
        case "hevc":
            return "H.265";
        default:
            return "H.264";
    }
}

function formatResolution(resolution: VideoResolution): string {
    return `${resolution.width} × ${resolution.height}`;
}

function snapshotMime(snapshot: Uint8Array): string {
    return snapshot[0] === 0xff && snapshot[1] === 0xd8 ? "image/jpeg" : "image/svg+xml";
}

interface AgentRowProps {
    agent: Agent;
    snapshot?: string;
    session?: SessionInfo;
    onConnect: (agent: Agent, settings: VideoSettings, renderBackend: RenderBackend) => void;
}

function AgentRow({ agent, snapshot, session, onConnect }: AgentRowProps) {
    const { t } = useTranslation();
    const [codec, setCodec] = useState<VideoCodec>(agent.capabilities.codecs[0] ?? "h264");
    const [resolutionIndex, setResolutionIndex] = useState(0);
    const [fps, setFps] = useState(agent.capabilities.frameRates[0] ?? 0);
    const [bitrateKbps, setBitrateKbps] = useState(12000);
    const [renderBackend, setRenderBackend] = useState<RenderBackend>("auto");
    const selectedCodec = agent.capabilities.codecs.includes(codec)
        ? codec
        : agent.capabilities.codecs[0];
    const selectedResolution =
        agent.capabilities.resolutions[resolutionIndex] ?? agent.capabilities.resolutions[0];
    const selectedResolutionIndex = agent.capabilities.resolutions[resolutionIndex]
        ? resolutionIndex
        : 0;
    const selectedFps = agent.capabilities.frameRates.includes(fps)
        ? fps
        : agent.capabilities.frameRates[0];
    const canConnect =
        selectedCodec !== undefined &&
        selectedResolution !== undefined &&
        selectedFps !== undefined &&
        selectedFps > 0 &&
        bitrateKbps > 0 &&
        !session;

    const connect = () => {
        if (session || !selectedCodec || !selectedResolution || !selectedFps) {
            return;
        }

        onConnect(
            agent,
            {
                codec: selectedCodec,
                resolution: selectedResolution,
                fps: selectedFps,
                bitrateKbps,
            },
            renderBackend,
        );
    };

    return (
        <article className='px-4 py-3 transition-colors hover:bg-zinc-900/40 sm:px-6'>
            <div className='flex flex-wrap items-center gap-3'>
                <div className='relative h-[63px] w-28 shrink-0 overflow-hidden border border-zinc-800 bg-black'>
                    {snapshot ? (
                        <img
                            className='h-full w-full object-cover'
                            src={snapshot}
                            alt={agent.name}
                        />
                    ) : (
                        <span className='flex h-full items-center justify-center text-[9px] tracking-[0.12em] text-zinc-700 uppercase'>
                            {t("agents.noPreview")}
                        </span>
                    )}
                </div>

                <div className='min-w-0 flex-1'>
                    <div className='flex min-w-0 items-center gap-2'>
                        <span
                            className={`h-1.5 w-1.5 shrink-0 ${session ? "bg-amber-400" : "bg-emerald-400"}`}
                        />
                        <h2 className='truncate font-sans text-sm font-semibold text-zinc-100'>
                            {agent.name}
                        </h2>
                        {session && (
                            <span className='shrink-0 border border-amber-900 bg-amber-950/40 px-1.5 py-0.5 text-[9px] tracking-[0.12em] text-amber-300 uppercase'>
                                {t("agents.occupied")}
                            </span>
                        )}
                    </div>
                    <p className='mt-0.5 truncate text-[10px] text-zinc-600'>{agent.id}</p>
                    {session && (
                        <p className='mt-0.5 truncate text-[10px] text-amber-500/80'>
                            {t("agents.session")}: {session.id}
                        </p>
                    )}
                    <div className='mt-1 flex flex-wrap gap-x-4 gap-y-1 text-[10px] text-zinc-500'>
                        <span>
                            {t("agents.codec")}:{" "}
                            {agent.capabilities.codecs.map(codecName).join(" / ") || "—"}
                        </span>
                        <span>
                            {t("agents.resolution")}:{" "}
                            {agent.capabilities.resolutions.map(formatResolution).join(" / ") ||
                                "—"}
                        </span>
                        <span>
                            {t("agents.frameRate")}:{" "}
                            {agent.capabilities.frameRates
                                .map((value) => `${value} FPS`)
                                .join(" / ") || "—"}
                        </span>
                    </div>
                </div>

                <form
                    className='flex w-full flex-wrap items-center gap-2 xl:w-auto'
                    onSubmit={(event) => {
                        event.preventDefault();
                        connect();
                    }}
                >
                    <select
                        aria-label={t("agents.codec")}
                        className={`${fieldClass} w-24`}
                        value={selectedCodec ?? ""}
                        disabled={Boolean(session) || agent.capabilities.codecs.length === 0}
                        onChange={(event) => setCodec(event.target.value as VideoCodec)}
                    >
                        {agent.capabilities.codecs.map((value) => (
                            <option key={value} value={value}>
                                {codecName(value)}
                            </option>
                        ))}
                    </select>

                    <select
                        aria-label={t("agents.renderer")}
                        className={`${fieldClass} w-32`}
                        value={renderBackend}
                        disabled={Boolean(session)}
                        onChange={(event) => setRenderBackend(event.target.value as RenderBackend)}
                    >
                        <option value='auto'>{t("agents.renderer.auto")}</option>
                        <option value='webgpu'>{t("agents.renderer.webgpu")}</option>
                        <option value='video'>{t("agents.renderer.video")}</option>
                    </select>

                    <select
                        aria-label={t("agents.resolution")}
                        className={`${fieldClass} w-28`}
                        value={
                            agent.capabilities.resolutions.length > 0 ? selectedResolutionIndex : ""
                        }
                        disabled={Boolean(session) || agent.capabilities.resolutions.length === 0}
                        onChange={(event) => setResolutionIndex(Number(event.target.value))}
                    >
                        {agent.capabilities.resolutions.map((resolution, index) => (
                            <option key={formatResolution(resolution)} value={index}>
                                {formatResolution(resolution)}
                            </option>
                        ))}
                    </select>

                    <select
                        aria-label={t("agents.frameRate")}
                        className={`${fieldClass} w-20`}
                        value={selectedFps ?? ""}
                        disabled={Boolean(session) || agent.capabilities.frameRates.length === 0}
                        onChange={(event) => setFps(Number(event.target.value))}
                    >
                        {agent.capabilities.frameRates.map((value) => (
                            <option key={value} value={value}>
                                {value} FPS
                            </option>
                        ))}
                    </select>

                    <div className='relative'>
                        <input
                            aria-label={t("agents.bitrate")}
                            className={`${fieldClass} w-28 pr-10`}
                            type='number'
                            min={1}
                            value={bitrateKbps}
                            disabled={Boolean(session)}
                            onChange={(event) => setBitrateKbps(Number(event.target.value))}
                        />
                        <span className='pointer-events-none absolute top-1/2 right-2 -translate-y-1/2 text-[8px] text-zinc-600'>
                            KBPS
                        </span>
                    </div>

                    <button
                        className='h-8 min-w-20 border border-amber-300 bg-amber-400 px-3 text-[10px] font-bold tracking-[0.1em] text-black uppercase transition-colors hover:bg-amber-300 disabled:cursor-not-allowed disabled:border-zinc-800 disabled:bg-zinc-900 disabled:text-zinc-600'
                        data-agent-id={agent.id}
                        id={`connect-${agent.id}`}
                        type='submit'
                        disabled={!canConnect}
                    >
                        {session ? t("agents.occupied") : t("agents.connect")}
                    </button>
                </form>
            </div>
        </article>
    );
}
