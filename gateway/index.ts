import init, { Gateway as NativeGateway } from "./dist/index.js";

/** Video codec accepted by a streaming profile. */
export type VideoCodec = "h264" | "hevc" | "av1";

/** One output resolution supported by an agent. */
export interface VideoResolution {
    /** Visible width in pixels. */
    width: number;
    /** Visible height in pixels. */
    height: number;
}

/** Console-selected video settings for one session. */
export interface VideoSettings {
    /** Encoder selected for the session. */
    codec: VideoCodec;
    /** Requested encoded resolution. */
    resolution: VideoResolution;
    /** Maximum output frame rate. */
    fps: number;
    /** Maximum target bitrate in kilobits per second. */
    bitrateKbps: number;
}

/** Video choices advertised by one agent. */
export interface VideoCapabilities {
    /** Encoder codecs available on the agent. */
    codecs: VideoCodec[];
    /** Resolutions accepted by the agent. */
    resolutions: VideoResolution[];
    /** Frame rates accepted by the agent. */
    frameRates: number[];
}

/** One STUN or TURN endpoint. */
export interface IceServer {
    /** STUN or TURN URLs. */
    urls: string[];
    /** Optional TURN username. */
    username?: string;
    /** Optional TURN credential. */
    credential?: string;
}

/** One SDP description. */
export interface SdpDescription {
    /** Role of this description in the offer/answer exchange. */
    type: "offer" | "answer" | "pranswer" | "rollback";
    /** Complete SDP payload. */
    sdp: string;
}

/** One ICE candidate. */
export interface IceCandidate {
    /** Candidate attribute line. */
    candidate: string;
    /** Media section identifier. */
    sdpMid: string;
    /** Zero-based media section index. */
    sdpMlineIndex: number;
}

/** One WebRTC signaling payload. */
export type Signal =
    | { kind: "offer"; value: SdpDescription }
    | { kind: "answer"; value: SdpDescription }
    | { kind: "iceCandidate"; value: IceCandidate };

/** How an agent obtains and streams one game. */
export type GameIntegration = "wgc" | "unrealBridge";

/** One launchable game exposed by an agent. */
export interface AgentGame {
    /** Stable game identifier unique within the owning agent. */
    id: string;
    /** Human-readable game name. */
    name: string;
    /** Integration used to run and stream this game. */
    integration: GameIntegration;
    /** Video choices accepted for this game. */
    capabilities: VideoCapabilities;
}

/** Selectable desktop or game source for one session. */
export type SessionTarget =
    | { kind: "desktop" }
    | { kind: "game"; game: string };

/** Public information about one connected agent. */
export interface Agent {
    /** Stable broker-assigned identifier. */
    id: string;
    /** Human-readable agent name. */
    name: string;
    /** Desktop capture choices, when desktop streaming is enabled. */
    desktop?: VideoCapabilities;
    /** Launchable games exposed by the agent. */
    games: AgentGame[];
    /** Session currently owning the agent, if any. */
    activeSession?: SessionInfo;
}

/** Immutable broker-created session metadata. */
export interface Session {
    /** Stable broker-assigned identifier. */
    id: string;
    /** Identifier of the agent bound to this session. */
    agent: string;
    /** Selected desktop or game source. */
    target: SessionTarget;
    /** Settings selected when the session was created. */
    settings: VideoSettings;
    /** ICE servers shared by the console and agent peers. */
    iceServers: IceServer[];
}

/** Public active-session metadata without transport credentials. */
export interface SessionInfo {
    /** Stable session identifier. */
    id: string;
    /** Identifier of the agent bound to this session. */
    agent: string;
    /** Selected desktop or game source. */
    target: SessionTarget;
    /** Settings selected when the session was created. */
    settings: VideoSettings;
}

/** Parameters used to enter one session. */
export interface SessionParams {
    /** Agent that should own the session. */
    agent: string;
    /** Selected desktop or game source. */
    target: SessionTarget;
    /** Requested video settings. */
    settings: VideoSettings;
}

/** Console agent discovery event. */
export type AgentEvent =
    /** Complete replacement for the console's agent list. */
    | { kind: "agentList"; value: { agents: Agent[] } }
    /** A new agent became available. */
    | { kind: "agentOnline"; value: { agent: Agent } }
    /** An existing agent changed its public capability set. */
    | { kind: "agentUpdated"; value: { agent: Agent } }
    /** An agent disconnected or stopped sending heartbeats. */
    | { kind: "agentOffline"; value: { agent: string; reason: string } };

/** One active bidirectional session channel. */
export interface SessionConnection {
    /** Broker-created session metadata. */
    session: Session;
    /**
     * Signals produced by the agent for this session.
     *
     * Cancelling this stream closes the session. The stream closes when the
     * agent closes its side.
     */
    output: ReadableStream<Signal>;
}

/**
 * Unbounded multi-producer/single-consumer channel with Rust-style semantics.
 *
 * `send` never waits for a receiver and returns `false` after closure.
 * `recv` returns queued values in FIFO order and resolves to `undefined` only
 * after the channel is closed and all queued values have been consumed.
 */
export class Channel<T> implements AsyncIterable<T> {
    private values: T[] = [];
    private receivers: Array<(result: IteratorResult<T>) => void> = [];
    private closed = false;

    /** Queues one value and wakes the oldest waiting receiver when present. */
    public send(value: T): boolean {
        if (this.closed) {
            return false;
        }

        const receiver = this.receivers.shift();
        if (receiver) {
            receiver({ done: false, value });
        } else {
            this.values.push(value);
        }

        return true;
    }

    /** Receives the next value, or `undefined` after drain and closure. */
    public async recv(): Promise<T | undefined> {
        if (this.values.length > 0) {
            return this.values.shift();
        }

        if (this.closed) {
            return undefined;
        }

        return new Promise<T | undefined>((resolve) => {
            this.receivers.push((result) => resolve(result.value));
        });
    }

    /** Closes the sender side after already queued values have been delivered. */
    public close(): void {
        if (this.closed) {
            return;
        }

        this.closed = true;

        while (this.receivers.length > 0) {
            const receiver = this.receivers.shift();
            const value = this.values.shift();

            receiver?.(
                value === undefined ? { done: true, value: undefined } : { done: false, value },
            );
        }
    }

    /** Returns the next value in FIFO order. */
    public async next(): Promise<IteratorResult<T>> {
        const value = await this.recv();

        return value === undefined ? { done: true, value: undefined } : { done: false, value };
    }

    /** Enables `for await (const value of channel)` consumption. */
    public [Symbol.asyncIterator](): AsyncIterator<T> {
        return this;
    }
}

/**
 * Transport adapter supplied by the application.
 *
 * The gateway owns yamux and protorpc framing but deliberately does not own
 * the physical connection. The adapter is responsible for forwarding binary
 * messages in both directions and reporting transport closure.
 *
 * All callbacks must preserve byte order. Implementations are responsible for
 * queuing outbound bytes until the physical transport is ready to send.
 */
export interface ConsoleObserver {
    /**
     * Subscribes to one transport input.
     *
     * `"message"` receives binary frames from the broker. `"close"` indicates
     * that the physical transport has ended and makes the WASM side observe
     * EOF.
     */
    on(name: "message", handler: (message: Uint8Array) => void): void;

    on(name: "close", handler: () => void): void;

    /** Sends one parsed agent event to the application event bus. */
    emit(name: "event", event: AgentEvent): void;

    /**
     * Sends one binary frame to the application-owned transport.
     *
     * The transport may use {@link Channel} to queue these frames while its
     * WebSocket is not writable.
     */
    emit(name: "message", message: Uint8Array): void;
}

/** Shared WASM initialization; concurrent service creation must not race it. */
let NATIVE_MODULE_INIT: Promise<void> | undefined;

/**
 * Console-side gateway service.
 *
 * Instances own a WASM yamux session and must not outlive their external
 * transport. Create a new service after reconnecting the physical transport,
 * and call {@link dispose} on the old instance.
 */
export class Gateway {
    private disposed = false;

    /** Wraps an initialized WASM gateway. */
    private constructor(private gateway: NativeGateway) {}

    /**
     * Initializes the WASM module once and returns the shared initialization
     * promise to every caller.
     */
    static initRuntime(): Promise<void> {
        NATIVE_MODULE_INIT ??= init()
            .then(() => undefined)
            .catch((error) => {
                NATIVE_MODULE_INIT = undefined;

                throw error;
            });

        return NATIVE_MODULE_INIT;
    }

    /**
     * Connects the gateway to an externally managed transport.
     *
     * Listeners are registered before the WASM gateway starts `WatchEvents`,
     * so neither the initial agent list nor the first outbound yamux bytes can
     * be lost.
     */
    static async create(observer: ConsoleObserver): Promise<Gateway> {
        await Gateway.initRuntime();

        const events = new EventTarget();

        {
            // Inbound transport bytes and closure are translated into events
            // consumed by the WASM EventIo bridge.
            observer.on("message", (message) => {
                events.dispatchEvent(
                    new CustomEvent("message", {
                        detail: message,
                    }),
                );
            });

            observer.on("close", () => {
                events.dispatchEvent(new CustomEvent("close"));
            });

            const send = (event: Event) => {
                observer.emit("message", (event as CustomEvent<Uint8Array>).detail);
            };

            // Outbound yamux bytes are handed to the application-owned transport.
            events.addEventListener("send", send);
        }

        {
            // The WASM watch stream publishes parsed AgentEvents to the caller.
            const publish = (event: Event) => {
                observer.emit("event", (event as CustomEvent<AgentEvent>).detail);
            };

            events.addEventListener("event", publish);
        }

        return new Gateway(await NativeGateway.new(events));
    }

    /**
     * Releases the WASM gateway and removes all transport listeners.
     *
     * This method is idempotent. Call it after transport closure or before
     * replacing a gateway with a new connection.
     */
    public dispose(): void {
        if (this.disposed) {
            return;
        }

        this.disposed = true;
        this.gateway.free();
    }

    /** Returns a point-in-time list of currently connected agents. */
    public async getAgents(): Promise<Agent[]> {
        return (await this.gateway.list_agents()) as Agent[];
    }

    /**
     * Returns a point-in-time list of active sessions and their agent bindings.
     *
     * Session lifecycle is intentionally not event-based. Call this method
     * whenever fresh occupancy information is required.
     */
    public async getSessions(): Promise<SessionInfo[]> {
        return (await this.gateway.list_sessions()) as SessionInfo[];
    }

    /**
     * Opens one bidirectional session.
     *
     * Signals written to `input` are forwarded into the dedicated OpenSession
     * RPC stream. Ending `input`, cancelling `output`, or transport closure
     * closes the session. The first response containing the session metadata
     * must arrive before this method resolves.
     */
    public async createSession(
        params: SessionParams,
        input: ReadableStream<Signal>,
    ): Promise<SessionConnection> {
        // The Rust bridge receives JS events rather than a JS stream directly.
        const inputTarget = new EventTarget();
        const response = (await this.gateway.open_session(params, inputTarget)) as {
            session: Session;
            output: EventTarget;
        };

        const reader = input.getReader();
        let inputActive = true;

        /**
         * Idempotently closes the console half of the RPC stream.
         *
         * Dispatching `close` is what tells the WASM bridge to terminate the
         * outgoing protorpc message stream. Cancelling the reader releases the
         * caller-owned input stream even when the agent closes first.
         */
        const closeInput = () => {
            if (!inputActive) {
                return;
            }

            inputActive = false;
            inputTarget.dispatchEvent(new Event("close"));
            void reader.cancel().catch(() => {});
        };

        // Forward caller-owned signals until input ends or the session closes.
        void (async () => {
            try {
                while (inputActive) {
                    const { done, value } = await reader.read();
                    if (done) {
                        break;
                    }

                    inputTarget.dispatchEvent(new CustomEvent("signal", { detail: value }));
                }
            } finally {
                closeInput();
            }
        })();

        // Assigned synchronously from ReadableStream.start below. The initial
        // no-op keeps cancel safe if the stream implementation changes.
        let stopOutput = (_closeController: boolean) => {};
        const output = new ReadableStream<Signal>({
            start(controller) {
                let finished = false;

                // Only enqueue while the JS stream is still open. A agent close
                // can race with a signal event already queued by the DOM.
                const onSignal = (event: globalThis.Event) => {
                    if (!finished) {
                        controller.enqueue((event as CustomEvent<Signal>).detail);
                    }
                };

                const onClose = () => {
                    stopOutput(true);
                };

                // Remove both listeners together so a closed session cannot
                // retain the response EventTarget or enqueue late signals.
                const cleanup = () => {
                    response.output.removeEventListener("signal", onSignal);
                    response.output.removeEventListener("close", onClose);
                };

                /**
                 * Terminates the session once.
                 *
                 * Remote closure closes the JS controller. Local cancellation
                 * leaves the controller in its already-cancelled state and
                 * only propagates closure to the input side.
                 */
                stopOutput = (closeController) => {
                    if (finished) {
                        return;
                    }

                    finished = true;
                    cleanup();
                    closeInput();

                    if (closeController) {
                        controller.close();
                    }
                };

                response.output.addEventListener("signal", onSignal);
                response.output.addEventListener("close", onClose);
            },
            cancel() {
                stopOutput(false);
            },
        });

        const connection: SessionConnection = {
            session: response.session,
            output,
        };

        return connection;
    }
}
