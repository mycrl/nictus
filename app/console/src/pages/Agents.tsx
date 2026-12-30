import { type ReactNode, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router-dom";

import {
    type Agent,
    type AgentEvent,
    type AgentState,
    type AgentStatusCode,
    type Source,
    type VideoCodec,
    type VideoResolution,
    type VideoSettings,
} from "@nictus/gateway";

import { formatBitrateMegabytesPerSecond } from "../bitrate";
import { LanguageSwitcher } from "../components/LanguageSwitcher";
import { gatewayClient } from "../services/gateway";

const fieldClass =
    "h-8 min-w-0 border border-zinc-800 bg-zinc-950 px-2 font-mono text-[11px] text-zinc-200 outline-none transition-colors focus:border-amber-400 disabled:cursor-not-allowed disabled:text-zinc-600";

export default function AgentsPage() {
    const { i18n, t } = useTranslation();
    const navigate = useNavigate();
    const [agents, setAgents] = useState<Agent[]>([]);
    const [states, setStates] = useState<Record<string, AgentState>>({});
    const [error, setError] = useState<string>();
    const [loaded, setLoaded] = useState(false);
    const [lastSync, setLastSync] = useState<Date>();

    useEffect(() => {
        let active = true;

        const refresh = async () => {
            try {
                const next = await gatewayClient.getAgents();
                if (!active) {
                    return;
                }

                setAgents(next);
                setError(undefined);
                setLoaded(true);
                setLastSync(new Date());
            } catch (reason) {
                if (active) {
                    setError(reason instanceof Error ? reason.message : String(reason));
                    setLoaded(true);
                }
            }
        };

        const unsubscribe = gatewayClient.onAgentsEvent((event: AgentEvent) => {
            if (!active) {
                return;
            }

            setStates((current) => ({
                ...current,
                [event.agentId]: event.state,
            }));
            setLastSync(new Date());
            void refresh();
        });

        void refresh();
        const interval = window.setInterval(() => void refresh(), 5_000);

        return () => {
            active = false;
            unsubscribe();
            window.clearInterval(interval);
        };
    }, []);

    const launch = (agent: Agent, source: Source, settings: VideoSettings) => {
        const query = new URLSearchParams({
            agent: agent.id,
            source: source.id,
            codec: settings.codec,
            width: settings.resolution.width.toString(),
            height: settings.resolution.height.toString(),
            fps: settings.fps.toString(),
            bitrate: settings.bitrateKbps.toString(),
        });

        setError(undefined);
        navigate(`/stream?${query.toString()}`);
    };

    const syncTime =
        lastSync?.toLocaleTimeString(i18n.resolvedLanguage ?? "en", {
            hour12: false,
        }) ?? "--:--:--";
    const sourceCount = agents.reduce((count, agent) => count + agent.sources.length, 0);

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
                            {sourceCount} {t("agents.metric.targets")}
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
                                    status={states[agent.id]?.systemStatus ?? "unspecified"}
                                    statusCode={states[agent.id]?.statusCode ?? "unspecified"}
                                >
                                    {agent.sources.length === 0 ? (
                                        <p className='text-xs text-zinc-600'>
                                            {t("agents.noTargets")}
                                        </p>
                                    ) : (
                                        <div className='grid gap-3 md:grid-cols-2 xl:grid-cols-3'>
                                            {agent.sources.map((source) => (
                                                <SourceCard
                                                    key={source.id}
                                                    source={source}
                                                    disabled={
                                                        states[agent.id]?.statusCode === "occupied"
                                                    }
                                                    onLaunch={(settings) =>
                                                        launch(agent, source, settings)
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
    status: AgentState["systemStatus"];
    statusCode: AgentStatusCode;
    children: ReactNode;
}

function AgentNode({ agent, status, statusCode, children }: AgentNodeProps) {
    const { t } = useTranslation();
    const color =
        status === "active"
            ? "bg-emerald-400"
            : status === "unspecified"
              ? "bg-zinc-600"
              : "bg-amber-400";

    return (
        <section
            className='border border-zinc-800 bg-zinc-950/40'
            data-agent-id={agent.id}
        >
            <header className='flex flex-wrap items-center justify-between gap-3 border-b border-zinc-800 px-4 py-3'>
                <div className='min-w-0'>
                    <div className='flex min-w-0 items-center gap-2'>
                        <span className={`h-1.5 w-1.5 shrink-0 ${color}`} />
                        <h2 className='truncate font-sans text-sm font-semibold text-zinc-100'>
                            {agent.name}
                        </h2>
                    </div>
                    <p className='mt-0.5 truncate text-[10px] text-zinc-600'>{agent.id}</p>
                </div>
                <div className='flex shrink-0 items-center gap-2'>
                    {statusCode === "occupied" && (
                        <span className='border border-amber-900 px-2 py-1 text-[9px] tracking-[0.1em] text-amber-300 uppercase'>
                            {t("agents.occupied")}
                        </span>
                    )}
                    <span className='border border-zinc-800 px-2 py-1 text-[9px] tracking-[0.1em] text-zinc-500 uppercase'>
                        {status}
                    </span>
                </div>
            </header>
            <div className='p-4'>{children}</div>
        </section>
    );
}

interface SourceCardProps {
    source: Source;
    disabled: boolean;
    onLaunch: (settings: VideoSettings) => void;
}

function SourceCard({ source, disabled, onLaunch }: SourceCardProps) {
    const { t } = useTranslation();
    const capabilities = source.capabilities;
    const [codec, setCodec] = useState<VideoCodec | undefined>(
        capabilities.codecs[0],
    );
    const [resolutionKey, setResolutionKey] = useState(() => {
        const resolution = capabilities.resolutions[0];

        return resolution ? `${resolution.width}x${resolution.height}` : "";
    });
    const [fps, setFps] = useState<number | undefined>(capabilities.frameRates[0]);
    const [bitrateKbps, setBitrateKbps] = useState<number | undefined>(
        capabilities.bitrateKbps[0],
    );
    const selectedCodec =
        codec !== undefined && capabilities.codecs.includes(codec)
            ? codec
            : capabilities.codecs[0];
    const selectedResolution =
        capabilities.resolutions.find(
            (candidate) => `${candidate.width}x${candidate.height}` === resolutionKey,
        ) ?? capabilities.resolutions[0];
    const selectedFps =
        fps !== undefined && capabilities.frameRates.includes(fps)
            ? fps
            : capabilities.frameRates[0];
    const selectedBitrate =
        bitrateKbps !== undefined && capabilities.bitrateKbps.includes(bitrateKbps)
            ? bitrateKbps
            : capabilities.bitrateKbps[0];
    const canLaunch =
        !disabled &&
        selectedCodec !== undefined &&
        selectedResolution !== undefined &&
        selectedFps !== undefined &&
        selectedFps > 0 &&
        selectedBitrate !== undefined &&
        selectedBitrate > 0;

    const launch = () => {
        if (
            disabled ||
            selectedCodec === undefined ||
            selectedResolution === undefined ||
            selectedFps === undefined ||
            selectedFps <= 0 ||
            selectedBitrate === undefined ||
            selectedBitrate <= 0
        ) {
            return;
        }

        onLaunch({
            codec: selectedCodec,
            resolution: selectedResolution,
            fps: selectedFps,
            bitrateKbps: selectedBitrate,
        });
    };

    return (
        <article
            className='border border-zinc-800 bg-black/30 p-4 transition-colors hover:border-zinc-600'
            data-source-id={source.id}
        >
            <div className='flex items-start justify-between gap-3'>
                <div className='min-w-0'>
                    <h3 className='truncate font-sans text-sm font-semibold text-zinc-100'>
                        {source.name}
                    </h3>
                    <p className='mt-0.5 truncate text-[10px] text-zinc-600'>{source.id}</p>
                </div>
                <span className='shrink-0 border border-zinc-800 px-2 py-1 text-[9px] tracking-[0.1em] text-zinc-500 uppercase'>
                    {source.type}
                </span>
            </div>

            {selectedCodec && selectedResolution && selectedFps && (
                <div className='mt-3 flex flex-wrap gap-x-3 gap-y-1 text-[10px] text-zinc-500'>
                    <span>{codecName(selectedCodec)}</span>
                    <span>{formatResolution(selectedResolution)}</span>
                    <span>{selectedFps} FPS</span>
                </div>
            )}

            <form
                className='mt-4 flex flex-wrap items-center gap-2'
                onSubmit={(event) => {
                    event.preventDefault();
                    launch();
                }}
            >
                <select
                    aria-label={t("agents.codec")}
                    className={`${fieldClass} min-w-44 flex-1`}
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
                        selectedResolution
                            ? `${selectedResolution.width}x${selectedResolution.height}`
                            : ""
                    }
                    disabled={disabled || capabilities.resolutions.length === 0}
                    onChange={(event) => setResolutionKey(event.target.value)}
                >
                    {capabilities.resolutions.map((value) => (
                        <option
                            key={`${value.width}x${value.height}`}
                            value={`${value.width}x${value.height}`}
                        >
                            {formatResolution(value)}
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

                <select
                    aria-label={t("agents.bitrate")}
                    className={`${fieldClass} w-28`}
                    value={selectedBitrate ?? ""}
                    disabled={disabled || capabilities.bitrateKbps.length === 0}
                    onChange={(event) => setBitrateKbps(Number(event.target.value))}
                >
                    {capabilities.bitrateKbps.map((value) => (
                        <option key={value} value={value}>
                            {formatBitrateMegabytesPerSecond(value)}
                        </option>
                    ))}
                </select>

                <button
                    className='h-8 min-w-20 border border-amber-300 bg-amber-400 px-3 text-[10px] font-bold tracking-[0.1em] text-black uppercase transition-colors hover:bg-amber-300 disabled:cursor-not-allowed disabled:border-zinc-800 disabled:bg-zinc-900 disabled:text-zinc-600'
                    data-source-id={source.id}
                    type='submit'
                    disabled={!canLaunch}
                >
                    {disabled
                        ? t("agents.occupied")
                        : source.type === "monitor"
                          ? t("agents.streamDesktop")
                          : t("agents.launch")}
                </button>
            </form>
        </article>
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
