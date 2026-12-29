/**
 * Nictus Agent bridge child-process C ABI.
 *
 * This library owns the Windows Named Pipe, length-prefixed JSON transport,
 * startup handshake, and post-startup signaling queue. Hosts poll events from
 * their own game-thread ticker and translate the JSON payloads to local Core
 * types. No media, textures, or Core handles cross this boundary.
 */

#ifndef NICTUS_AGENT_BRIDGE_H
#define NICTUS_AGENT_BRIDGE_H
#pragma once

#include <stddef.h>
#include <stdint.h>

#if defined(_WIN32)
#if defined(NICTUS_AGENT_BRIDGE_STATIC)
#define NICTUS_AGENT_BRIDGE_API
#elif defined(NICTUS_AGENT_BRIDGE_EXPORTS)
#define NICTUS_AGENT_BRIDGE_API __declspec(dllexport)
#else
#define NICTUS_AGENT_BRIDGE_API __declspec(dllimport)
#endif
#define NICTUS_AGENT_BRIDGE_CALL __cdecl
#else
#define NICTUS_AGENT_BRIDGE_API __attribute__((visibility("default")))
#define NICTUS_AGENT_BRIDGE_CALL
#endif

#ifdef __cplusplus
extern "C"
{
#endif

/** Binary ABI implemented by this header. */
#define NICTUS_AGENT_BRIDGE_ABI_VERSION 1u

    /** Result of an FFI operation. */
    typedef enum NictusAgentBridgeStatus
    {
        NictusAgentBridgeStatusOk = 0,
        NictusAgentBridgeStatusTimeout = 1,
        NictusAgentBridgeStatusClosed = 2,
        NictusAgentBridgeStatusInvalidArgument = 3,
        NictusAgentBridgeStatusInvalidState = 4,
        NictusAgentBridgeStatusInternalError = 5,
    } NictusAgentBridgeStatus;

    /** Event produced by the bridge worker. */
    typedef enum NictusAgentBridgeEventKind
    {
        NictusAgentBridgeEventStart = 0,
        NictusAgentBridgeEventSignal = 1,
        NictusAgentBridgeEventState = 2,
        NictusAgentBridgeEventError = 3,
        NictusAgentBridgeEventClosed = 4,
    } NictusAgentBridgeEventKind;

    /**
     * One owned event returned by nictus_agent_bridge_client_poll.
     *
     * Start and Signal payloads are UTF-8 JSON. State is the lowercase state
     * name without quotes. Error and Closed carry UTF-8 diagnostic text. The
     * caller owns payload until passing the event to
     * nictus_agent_bridge_event_free.
     */
    typedef struct NictusAgentBridgeEvent
    {
        NictusAgentBridgeEventKind kind;
        char *payload;
        size_t payload_size;
    } NictusAgentBridgeEvent;

    /** Opaque game-side bridge client. */
    typedef struct NictusAgentBridgeClient NictusAgentBridgeClient;

    /** Returns the ABI implemented by the loaded library. */
    NICTUS_AGENT_BRIDGE_API uint32_t NICTUS_AGENT_BRIDGE_CALL nictus_agent_bridge_get_abi_version(void);

    /**
     * Creates a bridge client and starts its worker thread.
     *
     * The worker connects to the Agent-owned pipe, waits for one session
     * request, and emits Start. Connection failures are reported through
     * Error/Closed events rather than this call.
     */
    NICTUS_AGENT_BRIDGE_API NictusAgentBridgeStatus NICTUS_AGENT_BRIDGE_CALL
    nictus_agent_bridge_client_create(NictusAgentBridgeClient **out_client);

    /**
     * Waits for one bridge event.
     *
     * timeout_ms == 0 polls without blocking. A successful call writes an
     * owned payload into out_event.
     */
    NICTUS_AGENT_BRIDGE_API NictusAgentBridgeStatus NICTUS_AGENT_BRIDGE_CALL
    nictus_agent_bridge_client_poll(NictusAgentBridgeClient *client,
                                    NictusAgentBridgeEvent *out_event,
                                    uint32_t timeout_ms);

    /** Releases one payload returned by nictus_agent_bridge_client_poll. */
    NICTUS_AGENT_BRIDGE_API void NICTUS_AGENT_BRIDGE_CALL nictus_agent_bridge_event_free(NictusAgentBridgeEvent *event);

    /** Completes the Agent's startup handshake after local session setup. */
    NICTUS_AGENT_BRIDGE_API NictusAgentBridgeStatus NICTUS_AGENT_BRIDGE_CALL
    nictus_agent_bridge_client_start_result(NictusAgentBridgeClient *client, uint8_t accepted, const char *error);

    /** Queues one local WebRTC signal encoded as bridge Signal JSON. */
    NICTUS_AGENT_BRIDGE_API NictusAgentBridgeStatus NICTUS_AGENT_BRIDGE_CALL
    nictus_agent_bridge_client_send_signal(NictusAgentBridgeClient *client, const char *signal_json);

    /** Reports one Core session state (0 new through 5 closed). */
    NICTUS_AGENT_BRIDGE_API NictusAgentBridgeStatus NICTUS_AGENT_BRIDGE_CALL
    nictus_agent_bridge_client_send_state(NictusAgentBridgeClient *client, uint32_t state);

    /** Reports one Core diagnostic message to the Agent. */
    NICTUS_AGENT_BRIDGE_API NictusAgentBridgeStatus NICTUS_AGENT_BRIDGE_CALL
    nictus_agent_bridge_client_send_error(NictusAgentBridgeClient *client, const char *message);

    /** Stops the worker and releases a client handle. */
    NICTUS_AGENT_BRIDGE_API void NICTUS_AGENT_BRIDGE_CALL
    nictus_agent_bridge_client_destroy(NictusAgentBridgeClient *client);

#ifdef __cplusplus
}
#endif

#endif
