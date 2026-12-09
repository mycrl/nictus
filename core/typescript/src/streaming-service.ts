import type { Gateway } from "@nictus/gateway";

import { MediaConnection } from "./media-connection.js";
import type { StreamingConnection } from "./streaming-connection.js";
import type { StreamingConnectionOptions, StreamRequest } from "./stream-types.js";

/**
 * High-level media streaming facade backed by an application-owned Gateway.
 *
 * The service owns only connections opened through {@link connect}. It does not
 * dispose the gateway and does not query node discovery, previews, or session
 * occupancy; applications use their Gateway for those operations.
 */
export class StreamingService {
    private readonly connections = new Map<string, StreamingConnection>();
    private closed = false;

    /**
     * Creates a service backed by an application-managed Gateway.
     */
    public constructor(private readonly gateway: Gateway) {}

    /**
     * Opens and tracks one media connection.
     *
     * The gateway derives session metadata and ICE servers server-side. This
     * method starts WebRTC negotiation before resolving.
     */
    public async connect(
        request: StreamRequest,
        options: StreamingConnectionOptions = {},
    ): Promise<StreamingConnection> {
        // Prevent opening a connection after the service has been disposed.
        if (this.closed) {
            throw new Error("streaming service is closed");
        }

        const connection = await MediaConnection.open(this.gateway, request, options);
        // Closes can race with negotiation. Never publish a connection into a
        // service that was closed while the gateway request was in flight.
        if (this.closed) {
            await connection.close();

            throw new Error("streaming service was closed while connecting");
        }

        this.connections.set(connection.id, connection);
        connection.addEventListener("close", () => {
            if (this.connections.get(connection.id) === connection) {
                this.connections.delete(connection.id);
            }
        });

        if (connection.isClosed) {
            this.connections.delete(connection.id);

            throw new Error("streaming connection closed while opening");
        }

        return connection;
    }

    /**
     * Returns one connection opened through this service.
     */
    public getConnection(sessionId: string): StreamingConnection | undefined {
        return this.connections.get(sessionId);
    }

    /**
     * Closes one tracked connection and removes it from the registry.
     */
    public async closeConnection(sessionId: string): Promise<void> {
        const connection = this.connections.get(sessionId);
        this.connections.delete(sessionId);
        await connection?.close();
    }

    /**
     * Closes every tracked connection while leaving the Gateway untouched.
     */
    public async close(): Promise<void> {
        if (this.closed) {
            return;
        }

        this.closed = true;
        // Closing is best-effort: one failed peer must not prevent other
        // connections from being released.
        await Promise.allSettled(
            Array.from(this.connections.values(), (connection) => connection.close()),
        );

        this.connections.clear();
    }
}
