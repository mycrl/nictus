/**
 * Nictus gateway native agent ABI.
 *
 * This API exposes the native agent role of the gateway control plane. It does
 * not encode, decode, or transport media frames. Media capture and WebRTC
 * streaming belong to nictus-core; this library carries gateway registration,
 * preview metadata, session discovery, and WebRTC signaling.
 *
 * Transport model
 * ---------------
 *
 * The application owns the physical WebSocket or equivalent connection.
 * Gateway owns yamux and protorpc framing behind that connection:
 *
 * 1. Create an agent with an observer.
 * 2. Call nictus_gateway_agent_start.
 * 3. Pass every inbound binary transport frame to
 *    nictus_gateway_agent_receive.
 * 4. Write every outbound chunk supplied to Observer.on_transport_send as one
 *    WebSocket Binary message.
 * 5. Report transport EOF with nictus_gateway_agent_transport_closed.
 *
 * Inbound chunks must be delivered in network receive order. Outbound chunks
 * must be written in callback order. Gateway treats each chunk as an ordered
 * byte range and does not preserve the original message boundary inside yamux.
 *
 * Lifetime and concurrency
 * ------------------------
 *
 * Input buffers are copied before the function returns unless a function
 * explicitly documents borrowed memory. Observer payload pointers are borrowed
 * and are valid only for the duration of the callback. Copy any bytes, JSON, or
 * diagnostic strings that must outlive the callback.
 *
 * Observer callbacks are serialized by gateway and may run on an internal
 * gateway worker thread. They are not delivered on a UI thread. A callback may
 * call non-destructive handle methods, but it must not call close or destroy on
 * the same agent because close waits for active callbacks to return.
 *
 * JSON API
 * --------
 *
 * Structured request and event payloads use the UTF-8 JSON contract selected by
 * nictus_gateway_get_json_api_version. JSON has no byte-order mark or trailing
 * NUL. JPEG previews and outbound transport chunks are raw bytes.
 */

#ifndef NICTUS_GATEWAY_H
#define NICTUS_GATEWAY_H
#pragma once

#include <stddef.h>
#include <stdint.h>

#if defined(_WIN32)
#if defined(NICTUS_GATEWAY_STATIC)
#define NICTUS_GATEWAY_API
#elif defined(NICTUS_GATEWAY_EXPORTS)
#define NICTUS_GATEWAY_API __declspec(dllexport)
#else
#define NICTUS_GATEWAY_API __declspec(dllimport)
#endif
#define NICTUS_GATEWAY_CALL __cdecl
#elif defined(__GNUC__) || defined(__clang__)
#define NICTUS_GATEWAY_API __attribute__((visibility("default")))
#define NICTUS_GATEWAY_CALL
#else
#define NICTUS_GATEWAY_API
#define NICTUS_GATEWAY_CALL
#endif

#ifdef __cplusplus
extern "C"
{
#endif

/**
 * ABI implemented by this header.
 *
 * Check this value against nictus_gateway_get_abi_version before calling any
 * other function. A mismatch means structure layout, calling convention, or
 * exported-function semantics may be incompatible.
 */
#define NICTUS_GATEWAY_ABI_VERSION 3u

/**
 * JSON schema version implemented by this header.
 *
 * This is independent of the binary ABI version. It changes when request or
 * event JSON fields, enum spellings, or required payload shapes change.
 */
#define NICTUS_GATEWAY_JSON_API_VERSION 2u

    /**
     * Result of a local operation, callback, or asynchronous request.
     */
    typedef enum NictusGatewayStatus
    {
        /**
         * The operation completed, the request was accepted, or a callback accepted
         * the supplied data.
         */
        NictusGatewayStatusOk = 0,

        /**
         * A pointer, length, identifier, UTF-8 string, or JSON payload is invalid.
         */
        NictusGatewayStatusInvalidArgument = 1,

        /**
         * The handle is not in the required lifecycle state.
         */
        NictusGatewayStatusInvalidState = 2,

        /**
         * The handle, callback stream, or physical transport is closed.
         */
        NictusGatewayStatusClosed = 3,

        /**
         * The request, session stream, or callback delivery was cancelled.
         */
        NictusGatewayStatusCancelled = 4,

        /**
         * Reserved for API compatibility. Observer callbacks do not use timeouts.
         */
        NictusGatewayStatusTimeout = 5,

        /**
         * The operation cannot progress until the application consumes pending data.
         *
         * Returned by Observer.on_transport_send when its write queue has no space.
         * Gateway retains the current transport chunk and waits for resume.
         */
        NictusGatewayStatusWouldBlock = 6,

        /**
         * The transport input queue is full.
         *
         * The caller must keep the current inbound byte range unchanged and retry
         * nictus_gateway_agent_receive before reading more network data.
         */
        NictusGatewayStatusQueueFull = 7,

        /**
         * The broker rejected the request or reported an agent/session failure.
         */
        NictusGatewayStatusRemoteError = 8,

        /**
         * The remote endpoint violated the gateway or protorpc wire protocol.
         */
        NictusGatewayStatusProtocolError = 9,

        /**
         * Gateway failed because of a local runtime or invariant failure.
         */
        NictusGatewayStatusInternalError = 10,

        /**
         * The requested operation is unavailable in this build.
         */
        NictusGatewayStatusUnsupported = 11,
    } NictusGatewayStatus;

    /**
     * Common agent handle options.
     *
     * Initialize with NICTUS_GATEWAY_OPTIONS_INIT or
     * nictus_gateway_options_init. struct_size enables append-only ABI evolution;
     * the loaded library reads only the prefix understood by that ABI version.
     */
    typedef struct NictusGatewayOptions
    {
        /**
         * Size of the caller-provided structure in bytes.
         */
        uint32_t struct_size;

        /**
         * Maximum number of queued observer events.
         *
         * Zero selects the library default. Transport output uses a separate path
         * and is not rejected because application events are waiting for dispatch.
         */
        uint32_t event_capacity;

        /**
         * Reserved for future ABI-compatible fields. Set to zero.
         */
        uint64_t reserved[2];
    } NictusGatewayOptions;

/**
 * Initializes options with the current ABI size and library defaults.
 */
#define NICTUS_GATEWAY_OPTIONS_INIT {sizeof(NictusGatewayOptions), 0u, {0u, 0u}}

    struct NictusGatewayEvent;

    /**
     * Observer callbacks installed on one agent handle.
     *
     * The observer structure itself is copied during
     * nictus_gateway_agent_create. The context pointer and callback function
     * pointers must remain valid until nictus_gateway_agent_destroy returns.
     *
     * Callback ordering and threading
     * -------------------------------
     *
     * Gateway serializes callbacks, but it may use more than one internal worker
     * over the handle lifetime. Callbacks must not assume a UI thread, a particular
     * OS thread, or synchronous execution on the thread that submitted a request.
     *
     * Both callbacks receive borrowed memory. Copy any data that must outlive the
     * callback before returning.
     */
    typedef struct NictusGatewayObserver
    {
        /**
         * Size of this structure in bytes. Set to sizeof(NictusGatewayObserver).
         */
        uint32_t struct_size;

        /**
         * Application-owned callback context passed through unchanged.
         */
        void *context;

        /**
         * Receives request and session events.
         *
         * The event and all pointers in it are valid only until the callback
         * returns. Request identifiers correlate asynchronous submissions with
         * completion events. Session identifiers are opaque native tokens used by
         * session_send and session_close.
         */
        void(NICTUS_GATEWAY_CALL *on_event)(void *context, const struct NictusGatewayEvent *event);

        /**
         * Delivers one ordered outbound transport chunk.
         *
         * The application should copy or enqueue the chunk and return Ok. If its
         * WebSocket write queue is full, return WouldBlock or QueueFull. Gateway
         * retains this exact chunk and all later chunks in order, then retries after
         * nictus_gateway_agent_resume_transport is called.
         *
         * Returning any other non-success status stops the transport. Returning
         * control must be fast; blocking here stalls the gateway control plane.
         */
        NictusGatewayStatus(NICTUS_GATEWAY_CALL *on_transport_send)(void *context,
                                                                    const uint8_t *data,
                                                                    uint64_t data_size);
    } NictusGatewayObserver;

/**
 * Initializes an observer. The application must set both callbacks afterward.
 */
#define NICTUS_GATEWAY_OBSERVER_INIT {sizeof(NictusGatewayObserver), NULL, NULL, NULL}

    /**
     * Kinds of events delivered by Observer.on_event.
     */
    typedef enum NictusGatewayEventKind
    {
        /**
         * Empty/uninitialized event kind. Never delivered to a callback.
         */
        NictusGatewayEventNone = 0,

        /**
         * A one-shot request completed or a long-lived request became active.
         *
         * For one-shot requests this is the terminal event. serve_sessions emits it
         * when session serving becomes active, then emits session events followed by
         * StreamClosed when the service terminates.
         */
        NictusGatewayEventRequestCompleted = 1,

        /**
         * A console opened a session with this agent.
         *
         * data contains JSON Session metadata. session_id is the native token used
         * for subsequent signaling.
         */
        NictusGatewayEventSessionOpened = 2,

        /**
         * A WebRTC signaling payload arrived for an open session.
         *
         * data contains a JSON Signal object.
         */
        NictusGatewayEventSessionSignal = 3,

        /**
         * An open session ended. This event is delivered at most once per session.
         */
        NictusGatewayEventSessionClosed = 4,

        /**
         * A long-lived request ended.
         *
         * Currently used by serve_sessions after cancellation, transport closure, or
         * broker shutdown.
         */
        NictusGatewayEventStreamClosed = 5,
    } NictusGatewayEventKind;

    /**
     * One borrowed event delivered to Observer.on_event.
     */
    typedef struct NictusGatewayEvent
    {
        /**
         * Event discriminator. It determines how data should be interpreted.
         */
        NictusGatewayEventKind kind;

        /**
         * Event result. Non-success values use message for diagnostics.
         */
        NictusGatewayStatus status;

        /**
         * Non-zero request identifier assigned by gateway.
         *
         * Request identifiers are unique within a handle and are never reused.
         */
        uint64_t request_id;

        /**
         * Opaque native session token, or zero for handle-level events.
         *
         * This is not the JSON Session.id. Session tokens are unique within a handle
         * and are never reused.
         */
        uint64_t session_id;

        /**
         * Borrowed UTF-8 JSON or raw event bytes. May be NULL when data_size is zero.
         */
        const uint8_t *data;

        /**
         * Exact byte length of data. JSON data is not NUL terminated.
         */
        uint64_t data_size;

        /**
         * Optional borrowed NUL-terminated UTF-8 diagnostic string. May be NULL.
         */
        const char *message;

        /**
         * Private ABI storage reserved for future use. Do not read or modify.
         */
        uint64_t reserved[4];
    } NictusGatewayEvent;

#if defined(__cplusplus)
    static_assert(sizeof(NictusGatewayStatus) == 4, "NictusGatewayStatus must be 32-bit");
    static_assert(sizeof(NictusGatewayEventKind) == 4, "NictusGatewayEventKind must be 32-bit");
#if defined(_WIN64) || defined(__x86_64__) || defined(__aarch64__)
    static_assert(sizeof(NictusGatewayOptions) == 24, "NictusGatewayOptions ABI size mismatch");
    static_assert(sizeof(NictusGatewayObserver) == 32, "NictusGatewayObserver ABI size mismatch");
    static_assert(sizeof(NictusGatewayEvent) == 80, "NictusGatewayEvent ABI size mismatch");
#endif
#elif defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
_Static_assert(sizeof(NictusGatewayStatus) == 4, "NictusGatewayStatus must be 32-bit");
_Static_assert(sizeof(NictusGatewayEventKind) == 4, "NictusGatewayEventKind must be 32-bit");
#if defined(_WIN64) || defined(__x86_64__) || defined(__aarch64__)
_Static_assert(sizeof(NictusGatewayOptions) == 24, "NictusGatewayOptions ABI size mismatch");
_Static_assert(sizeof(NictusGatewayObserver) == 32, "NictusGatewayObserver ABI size mismatch");
_Static_assert(sizeof(NictusGatewayEvent) == 80, "NictusGatewayEvent ABI size mismatch");
#endif
#endif

    /**
     * Returns the binary ABI version implemented by the loaded library.
     */
    NICTUS_GATEWAY_API uint32_t NICTUS_GATEWAY_CALL nictus_gateway_get_abi_version(void);

    /**
     * Returns the JSON schema version implemented by the loaded library.
     */
    NICTUS_GATEWAY_API uint32_t NICTUS_GATEWAY_CALL nictus_gateway_get_json_api_version(void);

    /**
     * Initializes options with the current structure size and defaults.
     *
     * NULL is accepted and ignored.
     */
    NICTUS_GATEWAY_API void NICTUS_GATEWAY_CALL nictus_gateway_options_init(NictusGatewayOptions *options);

    /**
     * Opaque agent handle.
     */
    typedef struct NictusGatewayAgent NictusGatewayAgent;

    /**
     * Creates an agent handle and copies the observer callbacks.
     *
     * options may be NULL for defaults. observer and both callbacks are required.
     * On failure, *out_agent is set to NULL. The returned handle has not started its
     * worker until nictus_gateway_agent_start succeeds.
     *
     * The context and callback function pointers must stay valid until
     * nictus_gateway_agent_destroy returns.
     */
    NICTUS_GATEWAY_API NictusGatewayStatus NICTUS_GATEWAY_CALL
    nictus_gateway_agent_create(const NictusGatewayOptions *options,
                                const NictusGatewayObserver *observer,
                                NictusGatewayAgent **out_agent);

    /**
     * Destroys an agent handle.
     *
     * NULL is accepted. This call closes the handle, waits for active callbacks and
     * the worker to stop, and frees all owned sessions and requests. No other
     * function may use the same handle concurrently with destroy.
     */
    NICTUS_GATEWAY_API void NICTUS_GATEWAY_CALL nictus_gateway_agent_destroy(NictusGatewayAgent *agent);

    /**
     * Starts the gateway worker and yamux transport runtime.
     *
     * Call once before receiving transport bytes. A second call returns
     * NictusGatewayStatusInvalidState.
     */
    NICTUS_GATEWAY_API NictusGatewayStatus NICTUS_GATEWAY_CALL nictus_gateway_agent_start(NictusGatewayAgent *agent);

    /**
     * Supplies one inbound binary chunk from the application-owned transport.
     *
     * The bytes are copied before this function returns and must be supplied in
     * network receive order. Only one thread may call this function at a time.
     *
     * If QueueFull is returned, no byte was accepted. Keep the same range and retry
     * before consuming another network frame.
     */
    NICTUS_GATEWAY_API NictusGatewayStatus NICTUS_GATEWAY_CALL nictus_gateway_agent_receive(NictusGatewayAgent *agent,
                                                                                            const uint8_t *data,
                                                                                            uint64_t data_size);

    /**
     * Reports that the application-owned transport reached EOF.
     *
     * This is idempotent. Gateway ends active protocol streams and accepts no more
     * inbound transport bytes.
     */
    NICTUS_GATEWAY_API NictusGatewayStatus NICTUS_GATEWAY_CALL
    nictus_gateway_agent_transport_closed(NictusGatewayAgent *agent);

    /**
     * Closes the agent, its requests, and its active sessions.
     *
     * This call is idempotent. It waits for active observer callbacks to finish and
     * prevents new callbacks from starting. The handle remains allocated until
     * nictus_gateway_agent_destroy.
     *
     * Do not call this function from the same handle's observer callback.
     */
    NICTUS_GATEWAY_API void NICTUS_GATEWAY_CALL nictus_gateway_agent_close(NictusGatewayAgent *agent);

    /**
     * Resumes transport delivery after on_transport_send returned WouldBlock or
     * QueueFull.
     *
     * Call this after the application's WebSocket write queue has capacity. Gateway
     * retries the retained chunk first and preserves the order of all later chunks.
     * Calling resume when transport is not blocked is harmless.
     */
    NICTUS_GATEWAY_API NictusGatewayStatus NICTUS_GATEWAY_CALL
    nictus_gateway_agent_resume_transport(NictusGatewayAgent *agent);

    /**
     * Requests best-effort cancellation of an asynchronous request or stream.
     *
     * Cancellation is delivered asynchronously through on_event. If the request has
     * already completed, this function returns InvalidState.
     */
    NICTUS_GATEWAY_API NictusGatewayStatus NICTUS_GATEWAY_CALL
    nictus_gateway_agent_cancel_request(NictusGatewayAgent *agent, uint64_t request_id);

    /**
     * Registers this agent with the broker.
     *
     * name is UTF-8 and does not require a NUL terminator. capabilities_json is a
     * JSON VideoCapabilities object. Both inputs are copied.
     *
     * A successful local submission returns a non-zero request_id. The terminal
     * RequestCompleted event contains JSON {"agentId":"..."}.
     *
     * Agents register at most once per handle.
     */
    NICTUS_GATEWAY_API NictusGatewayStatus NICTUS_GATEWAY_CALL
    nictus_gateway_agent_register(NictusGatewayAgent *agent,
                                  const uint8_t *name,
                                  uint64_t name_size,
                                  const uint8_t *capabilities_json,
                                  uint64_t capabilities_json_size,
                                  uint64_t *out_request_id);

    /**
     * Sends one heartbeat for the registered agent.
     *
     * A successful local submission returns a request_id. The terminal event
     * contains JSON null.
     */
    NICTUS_GATEWAY_API NictusGatewayStatus NICTUS_GATEWAY_CALL
    nictus_gateway_agent_send_heartbeat(NictusGatewayAgent *agent, uint64_t *out_request_id);

    /**
     * Uploads one raw JPEG browser preview.
     *
     * The JPEG bytes are copied. A successful local submission returns a
     * request_id. The terminal event contains JSON {"revision":123}.
     */
    NICTUS_GATEWAY_API NictusGatewayStatus NICTUS_GATEWAY_CALL
    nictus_gateway_agent_upload_snapshot(NictusGatewayAgent *agent,
                                         const uint8_t *jpeg,
                                         uint64_t jpeg_size,
                                         uint64_t *out_request_id);

    /**
     * Starts serving console-opened WebRTC signaling sessions.
     *
     * RequestCompleted with JSON null means serving is active. Later SessionOpened,
     * SessionSignal, and SessionClosed events carry the request_id submitted here.
     * Cancellation or handle closure produces StreamClosed.
     *
     * Only one serving request may be active per handle.
     */
    NICTUS_GATEWAY_API NictusGatewayStatus NICTUS_GATEWAY_CALL
    nictus_gateway_agent_serve_sessions(NictusGatewayAgent *agent, uint64_t *out_request_id);

    /**
     * Sends one JSON Signal into an open agent session.
     *
     * Success means the signal was accepted for ordered delivery. It does not wait
     * for WebRTC negotiation or for the broker to process the payload.
     */
    NICTUS_GATEWAY_API NictusGatewayStatus NICTUS_GATEWAY_CALL
    nictus_gateway_agent_session_send(NictusGatewayAgent *agent,
                                      uint64_t session_id,
                                      const uint8_t *signal_json,
                                      uint64_t signal_json_size);

    /**
     * Requests closure of one agent session.
     *
     * This call is idempotent while the session remains known. SessionClosed is
     * delivered asynchronously.
     */
    NICTUS_GATEWAY_API NictusGatewayStatus NICTUS_GATEWAY_CALL
    nictus_gateway_agent_session_close(NictusGatewayAgent *agent, uint64_t session_id);

#ifdef __cplusplus
}
#endif

#endif
