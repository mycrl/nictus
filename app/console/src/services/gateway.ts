import {
    Gateway,
    type ConsoleObserver,
    type Agent,
    type AgentEvent,
    type SessionInfo,
} from "@nictus/gateway";

import {
    type AsyncFrameTextureProcessor,
    type CanvasOutputProvider,
    type MediaSession,
    type SessionParams,
    MediaSessionConfig,
    Nictus,
} from "@nictus/core";

/** Application-owned WebSocket transport for the gateway byte stream. */
class WebSocketGatewayTransport implements ConsoleObserver {
    private readonly socket: WebSocket;
    private readonly outbound: Uint8Array[] = [];
    private readonly messageHandlers = new Set<(message: Uint8Array) => void>();
    private readonly closeHandlers = new Set<() => void>();
    private readonly eventHandler: (event: AgentEvent) => void;
    private readonly closedPromise: Promise<void>;
    private resolveClosed!: () => void;
    private stopped = false;
    private finished = false;

    public constructor(url: string, eventHandler: (event: AgentEvent) => void) {
        this.eventHandler = eventHandler;
        this.closedPromise = new Promise((resolve) => {
            this.resolveClosed = resolve;
        });

        this.socket = new WebSocket(url);
        this.socket.binaryType = "arraybuffer";
        this.socket.addEventListener("open", () => this.flush());
        this.socket.addEventListener("message", (event) => this.handleMessage(event));
        this.socket.addEventListener("error", () => this.socket.close());
        this.socket.addEventListener("close", () => {
            this.stopped = true;
            this.finish();
        });
    }

    public get closed(): Promise<void> {
        return this.closedPromise;
    }

    public on(name: "message", handler: (message: Uint8Array) => void): void;
    public on(name: "close", handler: () => void): void;
    public on(
        name: "message" | "close",
        handler: ((message: Uint8Array) => void) | (() => void),
    ): void {
        if (name === "message") {
            this.messageHandlers.add(handler as (message: Uint8Array) => void);
        } else {
            this.closeHandlers.add(handler as () => void);
        }
    }

    public emit(name: "event", event: AgentEvent): void;
    public emit(name: "message", message: Uint8Array): void;
    public emit(name: "event" | "message", payload: AgentEvent | Uint8Array): void {
        if (name === "event") {
            this.eventHandler(payload as AgentEvent);

            return;
        }

        this.outbound.push(payload as Uint8Array);
        this.flush();
    }

    public close(): void {
        if (this.stopped) {
            return;
        }

        this.stopped = true;
        this.outbound.length = 0;
        this.socket.close();
        this.finish();
    }

    private handleMessage(event: MessageEvent): void {
        if (this.stopped) {
            return;
        }

        const data = event.data;
        let message: Uint8Array | undefined;

        if (data instanceof ArrayBuffer) {
            message = new Uint8Array(data);
        } else if (ArrayBuffer.isView(data)) {
            message = new Uint8Array(data.buffer, data.byteOffset, data.byteLength).slice();
        }

        if (!message) {
            return;
        }

        for (const handler of this.messageHandlers) {
            handler(message);
        }
    }

    private finish(): void {
        if (this.finished) {
            return;
        }

        this.finished = true;
        for (const handler of this.closeHandlers) {
            handler();
        }

        this.closeHandlers.clear();
        this.resolveClosed();
    }

    private flush(): void {
        if (this.stopped || this.socket.readyState !== WebSocket.OPEN) {
            return;
        }

        while (this.outbound.length > 0) {
            const message = this.outbound[0];
            const payload = new Uint8Array(message.byteLength);
            payload.set(message);

            try {
                this.socket.send(payload.buffer);
                this.outbound.shift();
            } catch {
                this.socket.close();

                return;
            }
        }
    }
}

interface GatewayClientApi {
    onAgentsEvent(handler: (event: AgentEvent) => void): () => void;
    getAgents(): Promise<Agent[]>;
    getSessions(): Promise<SessionInfo[]>;
    getSnapshot(agentId: string): Promise<Uint8Array | undefined>;
    openSession(
        params: SessionParams,
        output: CanvasOutputProvider,
        options?: SessionOpenOptions,
    ): Promise<MediaSession>;
}

interface SessionOpenOptions {
    inputElement?: HTMLElement;
    asyncFrameProcessors?: readonly AsyncFrameTextureProcessor[];
}

class GatewayRuntime implements GatewayClientApi {
    private readonly agentHandlers = new Set<(event: AgentEvent) => void>();
    private gateway?: Gateway;
    private service?: Nictus;
    private transport?: WebSocketGatewayTransport;
    private connecting?: Promise<Gateway>;
    private reconnectTimer?: number;
    private reconnectAttempt = 0;
    private generation = 0;
    private closed = false;

    public onAgentsEvent(handler: (event: AgentEvent) => void): () => void {
        this.agentHandlers.add(handler);

        if (this.gateway) {
            void this.gateway
                .getAgents()
                .then((agents) => handler({ kind: "agentList", value: { agents } }))
                .catch(() => this.scheduleReconnect());
        } else {
            void this.ensureGateway().catch(() => this.scheduleReconnect());
        }

        return () => this.agentHandlers.delete(handler);
    }

    public async getAgents(): Promise<Agent[]> {
        return (await this.ensureGateway()).getAgents();
    }

    public async getSessions(): Promise<SessionInfo[]> {
        return (await this.ensureGateway()).getSessions();
    }

    public async getSnapshot(agentId: string): Promise<Uint8Array | undefined> {
        return (await this.ensureGateway()).getSnapshot(agentId);
    }

    public async openSession(
        params: SessionParams,
        output: CanvasOutputProvider,
        options: SessionOpenOptions = {},
    ): Promise<MediaSession> {
        await this.ensureGateway();

        const session = await this.service!.createMediaSession(
            new MediaSessionConfig({
                audioEnabled: true,
                output,
                inputElement: options.inputElement,
                asyncFrameProcessors: options.asyncFrameProcessors,
            }),
            params,
            {},
        );

        await session.start();

        return session;
    }

    public dispose(): void {
        this.closed = true;

        if (this.reconnectTimer !== undefined) {
            window.clearTimeout(this.reconnectTimer);
            this.reconnectTimer = undefined;
        }

        this.transport?.close();
        void this.service?.close();
        this.gateway?.dispose();
        this.service = undefined;
        this.gateway = undefined;
        this.agentHandlers.clear();
    }

    private ensureGateway(): Promise<Gateway> {
        if (this.gateway) {
            return Promise.resolve(this.gateway);
        }

        this.connecting ??= (async () => {
            const generation = this.generation;
            const transport = new WebSocketGatewayTransport(
                `${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/api/console/stream`,
                (event) => {
                    for (const handler of this.agentHandlers) {
                        handler(event);
                    }
                },
            );

            this.transport = transport;
            const closing = transport.closed.then(() => {
                if (this.transport !== transport) {
                    return;
                }

                this.transport = undefined;
                void this.service?.close();
                this.gateway?.dispose();
                this.service = undefined;
                this.gateway = undefined;
                this.connecting = undefined;
                this.generation += 1;
                this.scheduleReconnect();
            });

            try {
                const gateway = await Gateway.create(transport);

                if (this.closed || generation !== this.generation) {
                    gateway.dispose();
                    transport.close();
                    await closing;

                    throw new Error("gateway connection was replaced");
                }

                this.gateway = gateway;
                this.service = new Nictus(gateway);
                this.reconnectAttempt = 0;

                return gateway;
            } catch (error) {
                transport.close();
                await closing;
                this.connecting = undefined;
                throw error;
            }
        })();

        return this.connecting;
    }

    private scheduleReconnect(): void {
        if (this.closed || this.reconnectTimer !== undefined || this.agentHandlers.size === 0) {
            return;
        }

        const delay = Math.min(10_000, 1_000 * 2 ** Math.min(this.reconnectAttempt, 4));
        this.reconnectAttempt += 1;
        this.reconnectTimer = window.setTimeout(() => {
            this.reconnectTimer = undefined;
            void this.ensureGateway().catch(() => this.scheduleReconnect());
        }, delay);
    }
}

export const gatewayClient = new GatewayRuntime();
