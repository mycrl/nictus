import { type ReactNode, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router-dom";

import {
    type Agent,
    type AgentEvent,
    type GameIntegration,
    type SessionTarget,
    type VideoCapabilities,
    type VideoCodec,
    type VideoResolution,
    type VideoSettings,
} from "@nictus/gateway";

import { LanguageSwitcher } from "../components/LanguageSwitcher";
import { gatewayClient } from "../services/gateway";

const fieldClass =
    "h-8 min-w-0 border border-zinc-800 bg-zinc-950 px-2 font-mono text-[11px] text-zinc-200 outline-none transition-colors focus:border-amber-400 disabled:cursor-not-allowed disabled:text-zinc-600";

export default function AgentsPage() {
    const { i18n, t } = useTranslation();
    const navigate = useNavigate();
    const [agents, setAgents] = useState<Agent[]>([]);
    const [error, setError] = useState<string>();
    const [loaded, setLoaded] = useState(false);
    const [lastSync, setLastSync] = useState<Date>();

    useEffect(() => {
        let active = true;

        const handle = (event: AgentEvent) => {
            if (!active) {
                return;
            }

            setLastSync(new Date());
            setError(undefined);
            setLoaded(true);

            if (event.kind === "agentList") {
                setAgents(event.value.agents);
            } else if (event.kind === "agentOnline") {
                setAgents((current) => [
                    ...current.filter((agent) => agent.id !== event.value.agent.id),
                    event.value.agent,
                ]);
            } else if (event.kind === "agentUpdated") {
                setAgents((current) =>
                    current.map((agent) =>
                        agent.id === event.value.agent.id ? event.value.agent : agent,
                    ),
                );
            } else if (event.kind === "agentOffline") {
                setAgents((current) =>
                    current.filter((agent) => agent.id !== event.value.agent),
                );
            }
        };
        const unsubscribe = gatewayClient.onAgentsEvent(handle);

        return () => {
            active = false;
            unsubscribe();
        };
    }, []);

    const launch = (agent: Agent, target: SessionTarget, settings: VideoSettings) => {
        const request = new URLSearchParams({
            agent: agent.id,
            target: target.kind,
            codec: settings.codec,
            width: settings.resolution.width.toString(),
            height: settings.resolution.height.toString(),
            fps: settings.fps.toString(),
            bitrate: settings.bitrateKbps.toString(),
        });
        if (target.kind === "game") {
            request.set("game", target.game);
        }

        setError(undefined);
        navigate(`/stream?${request.toString()}`);
    };

    const syncTime =
        lastSync?.toLocaleTimeString(i18n.resolvedLanguage ?? "en", {
            hour12: false,
        }) ?? "--:--:--";
    const targetCount = agents.reduce(
        (count, agent) => count + agent.games.length + (agent.desktop ? 1 : 0),
        0,
    );
    const sessionCount = agents.filter((agent) => agent.activeSession).length;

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
                            {targetCount} {t("agents.metric.targets")}
                        </span>
                        <span className='text-[11px] text-zinc-500'>
                            {sessionCount} {t("agents.metric.sessions")}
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
                        <div className='space-y-6 p-4 sm:p-6'>
                            {agents.map((agent) => (
                                <AgentNode
                                    key={agent.id}
                                    agent={agent}
                                >
                                    {!agent.desktop && agent.games.length === 0 ? (
                                        <p className='text-xs text-zinc-600'>
                                            {t("agents.noTargets")}
                                        </p>
                                    ) : (
                                        <div className='grid gap-3 md:grid-cols-2 xl:grid-cols-3'>
                                            {agent.desktop && (
                                                <TargetCard
                                                    id='desktop'
                                                    name={t("agents.desktop")}
                                                    capabilities={agent.desktop}
                                                    badge={t("agents.mode.desktop")}
                                                    agentOccupied={Boolean(agent.activeSession)}
                                                    active={
                                                        agent.activeSession?.target.kind ===
                                                        "desktop"
                                                    }
                                                    actionLabel={t("agents.streamDesktop")}
                                                    onLaunch={(settings) =>
                                                        launch(
                                                            agent,
                                                            { kind: "desktop" },
                                                            settings,
                                                        )
                                                    }
                                                />
                                            )}
                                            {agent.games.map((game) => (
                                                <TargetCard
                                                    key={game.id}
                                                    id={game.id}
                                                    name={game.name}
                                                    capabilities={game.capabilities}
                                                    badge={integrationName(game.integration, t)}
                                                    agentOccupied={Boolean(agent.activeSession)}
                                                    active={
                                                        agent.activeSession?.target.kind === "game" &&
                                                        agent.activeSession.target.game ===
                                                            game.id
                                                    }
                                                    actionLabel={t("agents.launch")}
                                                    onLaunch={(settings) =>
                                                        launch(
                                                            agent,
                                                            { kind: "game", game: game.id },
                                                            settings,
                                                        )
                                                    }
                                                />
                                            ))}
                                        </div>
                                    )}
                                </AgentNode>
                            ))}
                        </div>
                    )}
                </section>
            </div>
        </main>
    );
}

interface AgentNodeProps {
    agent: Agent;
    children: ReactNode;
}

function AgentNode({ agent, children }: AgentNodeProps) {
    const { t } = useTranslation();

    return (
        <section
            className='border border-zinc-800 bg-zinc-950/40'
            data-agent-id={agent.id}
        >
            <header className='flex flex-wrap items-center justify-between gap-3 border-b border-zinc-800 px-4 py-3'>
                <div className='min-w-0'>
                    <div className='flex min-w-0 items-center gap-2'>
                        <span
                            className={`h-1.5 w-1.5 shrink-0 ${
                                agent.activeSession ? "bg-amber-400" : "bg-emerald-400"
                            }`}
                        />
                        <h2 className='truncate font-sans text-sm font-semibold text-zinc-100'>
                            {agent.name}
                        </h2>
                        {agent.activeSession && (
                            <span className='shrink-0 border border-amber-900 bg-amber-950/40 px-1.5 py-0.5 text-[9px] tracking-[0.12em] text-amber-300 uppercase'>
                                {t("agents.active")}
                            </span>
                        )}
                    </div>
                    <p className='mt-0.5 truncate text-[10px] text-zinc-600'>{agent.id}</p>
                </div>
                {agent.activeSession && (
                    <p className='truncate text-[10px] text-amber-500/80'>
                        {t("agents.session")}: {agent.activeSession.id}
                    </p>
                )}
            </header>
            <div className='p-4'>{children}</div>
        </section>
    );
}

interface TargetCardProps {
    id: string;
    name: string;
    capabilities: VideoCapabilities;
    badge: string;
    agentOccupied: boolean;
    active: boolean;
    actionLabel: string;
    onLaunch: (settings: VideoSettings) => void;
}

function TargetCard({
    id,
    name,
    capabilities,
    badge,
    agentOccupied,
    active,
    actionLabel,
    onLaunch,
}: TargetCardProps) {
    const { t } = useTranslation();
    const [codec, setCodec] = useState<VideoCodec>(
        capabilities.codecs[0] ?? "h264",
    );
    const [resolutionIndex, setResolutionIndex] = useState(0);
    const [fps, setFps] = useState(capabilities.frameRates[0] ?? 0);
    const [bitrateKbps, setBitrateKbps] = useState(3000);
    const selectedCodec = capabilities.codecs.includes(codec)
        ? codec
        : capabilities.codecs[0];
    const selectedResolution =
        capabilities.resolutions[resolutionIndex] ?? capabilities.resolutions[0];
    const selectedResolutionIndex = capabilities.resolutions[resolutionIndex]
        ? resolutionIndex
        : 0;
    const selectedFps = capabilities.frameRates.includes(fps)
        ? fps
        : capabilities.frameRates[0];
    const disabled = agentOccupied;
    const canLaunch =
        !disabled &&
        selectedCodec !== undefined &&
        selectedResolution !== undefined &&
        selectedFps !== undefined &&
        selectedFps > 0 &&
        bitrateKbps > 0;

    const launch = () => {
        if (disabled || !selectedCodec || !selectedResolution || !selectedFps) {
            return;
        }

        onLaunch({
            codec: selectedCodec,
            resolution: selectedResolution,
            fps: selectedFps,
            bitrateKbps,
        });
    };

    return (
        <article
            className={`border p-4 transition-colors ${
                active
                    ? "border-amber-700 bg-amber-950/20"
                    : disabled
                      ? "cursor-not-allowed border-zinc-900 bg-zinc-950/30"
                      : "cursor-pointer border-zinc-800 bg-black/30 hover:border-zinc-600"
            }`}
            data-target-id={id}
            onClick={(event) => {
                const target = event.target as HTMLElement;
                if (!target.closest("select, input, button")) {
                    launch();
                }
            }}
        >
            <div className='flex items-start justify-between gap-3'>
                <div className='min-w-0'>
                    <h3 className='truncate font-sans text-sm font-semibold text-zinc-100'>
                        {name}
                    </h3>
                    <p className='mt-0.5 truncate text-[10px] text-zinc-600'>{id}</p>
                </div>
                <span className='shrink-0 border border-zinc-800 px-2 py-1 text-[9px] tracking-[0.1em] text-zinc-500 uppercase'>
                    {badge}
                </span>
            </div>

            <div className='mt-3 flex flex-wrap gap-x-3 gap-y-1 text-[10px] text-zinc-500'>
                <span>
                    {t("agents.codec")}:{" "}
                    {capabilities.codecs.map(codecName).join(" / ") || "—"}
                </span>
                <span>
                    {t("agents.resolution")}:{" "}
                    {capabilities.resolutions.map(formatResolution).join(" / ") || "—"}
                </span>
            </div>

            <form
                className='mt-4 flex flex-wrap items-center gap-2'
                onSubmit={(event) => {
                    event.preventDefault();
                    launch();
                }}
            >
                <select
                    aria-label={t("agents.codec")}
                    className={`${fieldClass} w-24`}
                    value={selectedCodec ?? ""}
                    disabled={disabled || capabilities.codecs.length === 0}
                    onChange={(event) => setCodec(event.target.value as VideoCodec)}
                >
                    {capabilities.codecs.map((value) => (
                        <option key={value} value={value}>
                            {codecName(value)}
                        </option>
                    ))}
                </select>

                <select
                    aria-label={t("agents.resolution")}
                    className={`${fieldClass} w-28`}
                    value={
                        capabilities.resolutions.length > 0
                            ? selectedResolutionIndex
                            : ""
                    }
                    disabled={disabled || capabilities.resolutions.length === 0}
                    onChange={(event) => setResolutionIndex(Number(event.target.value))}
                >
                    {capabilities.resolutions.map((resolution, index) => (
                        <option key={formatResolution(resolution)} value={index}>
                            {formatResolution(resolution)}
                        </option>
                    ))}
                </select>

                <select
                    aria-label={t("agents.frameRate")}
                    className={`${fieldClass} w-20`}
                    value={selectedFps ?? ""}
                    disabled={disabled || capabilities.frameRates.length === 0}
                    onChange={(event) => setFps(Number(event.target.value))}
                >
                    {capabilities.frameRates.map((value) => (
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
                        disabled={disabled}
                        onChange={(event) => setBitrateKbps(Number(event.target.value))}
                    />
                    <span className='pointer-events-none absolute top-1/2 right-2 -translate-y-1/2 text-[8px] text-zinc-600'>
                        KBPS
                    </span>
                </div>

                <button
                    className='h-8 min-w-20 border border-amber-300 bg-amber-400 px-3 text-[10px] font-bold tracking-[0.1em] text-black uppercase transition-colors hover:bg-amber-300 disabled:cursor-not-allowed disabled:border-zinc-800 disabled:bg-zinc-900 disabled:text-zinc-600'
                    data-target-id={id}
                    type='submit'
                    disabled={!canLaunch}
                >
                    {active
                        ? t("agents.active")
                        : disabled
                          ? t("agents.occupied")
                          : actionLabel}
                </button>
            </form>
        </article>
    );
}

function integrationName(
    integration: GameIntegration,
    t: ReturnType<typeof useTranslation>["t"],
): string {
    return integration === "unrealBridge"
        ? t("agents.mode.unrealBridge")
        : t("agents.mode.wgc");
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
