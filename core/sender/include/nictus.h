/**
 * Nictus Core native sender ABI.
 *
 * The raw-session API owns WebRTC media sessions fed by application-provided
 * frames. It does not itself capture desktop or window content, inject input,
 * or depend on Nictus Gateway. The engine adapter copies a game render target
 * into shared textures and submits them through this API.
 *
 * Threading
 * ---------
 *
 * Runtime and session functions may be called from game, render, or worker
 * threads. Session commands are copied into a bounded queue and executed on
 * one dedicated session thread. Configuration and signal strings are read
 * before the corresponding function returns.
 *
 * Observer callbacks are serialized by the library but may run on the session
 * or WebRTC worker thread. Event pointers are borrowed until the callback
 * returns. Engine wrappers must copy payloads before returning and dispatch
 * them on the game thread.
 *
 * Shared video
 * ------------
 *
 * The engine adapter owns a D3D12 shared texture ring and one shared fence.
 * Register each opened resource once. For every frame:
 *
 * 1. Copy the game render target into a free shared ring slot.
 * 2. Signal the shared fence with wait_fence_value.
 * 3. Call nictus_core_raw_session_submit_video.
 * 4. Reuse the slot after TextureReleased, or wait for release_fence_value.
 *
 * Core opens the D3D12 shared texture and fence through its D3D11 device,
 * converts the texture to NV12, and passes it to the selected encoder. The
 * runtime adapter LUID must identify the same physical adapter as the engine.
 */

#ifndef NICTUS_H
#define NICTUS_H
#pragma once

#include <stddef.h>
#include <stdint.h>

#if defined(_WIN32)
#if defined(NICTUS_CORE_STATIC)
#define NICTUS_CORE_API
#elif defined(NICTUS_CORE_EXPORTS)
#define NICTUS_CORE_API __declspec(dllexport)
#else
#define NICTUS_CORE_API __declspec(dllimport)
#endif
#define NICTUS_CORE_CALL __cdecl
#elif defined(__GNUC__) || defined(__clang__)
#define NICTUS_CORE_API __attribute__((visibility("default")))
#define NICTUS_CORE_CALL
#else
#define NICTUS_CORE_API
#define NICTUS_CORE_CALL
#endif

#ifdef __cplusplus
extern "C"
{
#endif

/** Binary ABI implemented by this header. */
#define NICTUS_CORE_ABI_VERSION 5u

/** Select NictusCoreOptions.adapter_luid_low and adapter_luid_high. */
#define NICTUS_CORE_OPTION_USE_ADAPTER_LUID 1u

    /** Result of a local operation or asynchronous session event. */
    typedef enum NictusCoreStatus
    {
        NictusCoreStatusOk = 0,
        NictusCoreStatusInvalidArgument = 1,
        NictusCoreStatusInvalidState = 2,
        NictusCoreStatusClosed = 3,
        NictusCoreStatusCancelled = 4,
        NictusCoreStatusTimeout = 5,
        NictusCoreStatusWouldBlock = 6,
        NictusCoreStatusQueueFull = 7,
        NictusCoreStatusRemoteError = 8,
        NictusCoreStatusProtocolError = 9,
        NictusCoreStatusInternalError = 10,
        NictusCoreStatusUnsupported = 11,
    } NictusCoreStatus;

    /** Runtime creation options. */
    typedef struct NictusCoreOptions
    {
        uint32_t struct_size;
        uint32_t command_capacity;
        uint32_t flags;
        uint32_t reserved0;
        uint32_t adapter_luid_low;
        int32_t adapter_luid_high;
        uint64_t reserved[2];
    } NictusCoreOptions;

#define NICTUS_CORE_OPTIONS_INIT {sizeof(NictusCoreOptions), 0u, 0u, 0u, 0u, 0, {0u, 0u}}

    /** Video codec identifier. */
    typedef enum NictusCoreVideoCodec
    {
        NictusCoreVideoCodecAV1 = 0,
        NictusCoreVideoCodecAVC = 1,
        NictusCoreVideoCodecHEVC = 2,
    } NictusCoreVideoCodec;

    /** Kind of event delivered to the application observer. */
    typedef enum NictusCoreEventKind
    {
        NictusCoreEventNone = 0,
        NictusCoreEventReady = 1,
        NictusCoreEventSignal = 2,
        NictusCoreEventState = 3,
        NictusCoreEventInput = 4,
        NictusCoreEventTextureReleased = 5,
        NictusCoreEventError = 6,
        NictusCoreEventClosed = 7,
    } NictusCoreEventKind;

    /** WebRTC connection state. */
    typedef enum NictusCoreSessionState
    {
        NictusCoreSessionStateNew = 0,
        NictusCoreSessionStateConnecting = 1,
        NictusCoreSessionStateConnected = 2,
        NictusCoreSessionStateDisconnected = 3,
        NictusCoreSessionStateFailed = 4,
        NictusCoreSessionStateClosed = 5,
    } NictusCoreSessionState;

    /** WebRTC signaling message kind. */
    typedef enum NictusCoreSignalKind
    {
        NictusCoreSignalOffer = 0,
        NictusCoreSignalAnswer = 1,
        NictusCoreSignalIceCandidate = 2,
    } NictusCoreSignalKind;

    /** Session description kind carried by an offer or answer. */
    typedef enum NictusCoreDescriptionType
    {
        NictusCoreDescriptionOffer = 0,
        NictusCoreDescriptionPrAnswer = 1,
        NictusCoreDescriptionAnswer = 2,
        NictusCoreDescriptionRollback = 3,
    } NictusCoreDescriptionType;

    /** Input event discriminator. */
    typedef enum NictusCoreInputKind
    {
        NictusCoreInputNone = 0,
        NictusCoreInputKeyboard = 1,
        NictusCoreInputMouseMoveRelative = 2,
        NictusCoreInputMouseMoveAbsolute = 3,
        NictusCoreInputMouseButton = 4,
        NictusCoreInputMouseWheel = 5,
        NictusCoreInputMouseHorizontalWheel = 6,
    } NictusCoreInputKind;

    /** How a keyboard event identifies its key. */
    typedef enum NictusCoreKeyKind
    {
        NictusCoreKeyNone = 0,
        NictusCoreKeyVirtual = 1,
        NictusCoreKeyScan = 2,
    } NictusCoreKeyKind;

    /** Engine-selected video resolution. */
    typedef struct NictusCoreVideoResolution
    {
        uint32_t width;
        uint32_t height;
    } NictusCoreVideoResolution;

    /** Engine-selected video settings. */
    typedef struct NictusCoreVideoSettings
    {
        NictusCoreVideoCodec codec;
        NictusCoreVideoResolution resolution;
        uint32_t fps;
        /** Minimum video bitrate in kilobits per second. */
        uint32_t min_bitrate_kbps;
        /** Initial target video bitrate in kilobits per second. */
        uint32_t bitrate_kbps;
        /** Maximum video bitrate in kilobits per second. */
        uint32_t max_bitrate_kbps;
    } NictusCoreVideoSettings;

    /** One STUN or TURN server. All strings are NUL-terminated UTF-8. */
    typedef struct NictusCoreIceServer
    {
        const char *const *urls;
        uint64_t urls_size;
        const char *username;
        const char *credential;
    } NictusCoreIceServer;

    /** Application-owned description of one session. */
    typedef struct NictusCoreSessionInfo
    {
        const char *id;
        NictusCoreVideoSettings settings;
        const NictusCoreIceServer *ice_servers;
        uint64_t ice_servers_size;
    } NictusCoreSessionInfo;

    /** Complete raw-session creation configuration. */
    typedef struct NictusCoreRawSessionConfig
    {
        NictusCoreSessionInfo session;
        uint8_t audio_enabled;
        /** Non-zero creates and emits the initial local WebRTC offer. */
        uint8_t active_offer;
    } NictusCoreRawSessionConfig;

    /** One SDP offer or answer. */
    typedef struct NictusCoreSessionDescription
    {
        NictusCoreDescriptionType kind;
        const char *sdp;
    } NictusCoreSessionDescription;

    /** One ICE candidate. */
    typedef struct NictusCoreIceCandidate
    {
        const char *candidate;
        const char *sdp_mid;
        uint8_t sdp_mline_index;
    } NictusCoreIceCandidate;

    /** One WebRTC signaling message. */
    typedef struct NictusCoreSignal
    {
        NictusCoreSignalKind kind;
        NictusCoreSessionDescription description;
        NictusCoreIceCandidate ice_candidate;
    } NictusCoreSignal;

    /** One typed keyboard or mouse event. */
    typedef struct NictusCoreInputEvent
    {
        int32_t kind;
        int32_t key_kind;
        uint16_t key_code;
        uint8_t extended;
        int32_t keyboard_state;
        int32_t mouse_button;
        int32_t mouse_state;
        int32_t dx;
        int32_t dy;
        uint16_t x;
        uint16_t y;
        int32_t wheel;
        int64_t timestamp_ms;
    } NictusCoreInputEvent;

    /**
     * One borrowed event delivered to the observer.
     *
     * Every pointer is valid only until the callback returns. Copy messages,
     * SDP text, candidate strings, and media identifiers that must outlive it.
     */
    typedef struct NictusCoreEvent
    {
        NictusCoreEventKind kind;
        NictusCoreStatus status;
        uint64_t slot_id;
        const char *message;
        NictusCoreInputEvent input;
        NictusCoreSessionState state;
        NictusCoreSignal signal;
        uint64_t reserved[4];
    } NictusCoreEvent;

    struct NictusCoreRuntime;
    struct NictusCoreRawSession;

    /**
     * Observer installed on one session.
     *
     * `context` and `on_event` must remain valid until the session is destroyed.
     * Callbacks may run on SDK worker threads and are serialized by the library.
     */
    typedef struct NictusCoreObserver
    {
        uint32_t struct_size;
        void *context;
        void(NICTUS_CORE_CALL *on_event)(void *context, const NictusCoreEvent *event);
    } NictusCoreObserver;

#define NICTUS_CORE_OBSERVER_INIT {sizeof(NictusCoreObserver), NULL, NULL}

    /** Returns the binary ABI version implemented by the loaded library. */
    NICTUS_CORE_API uint32_t NICTUS_CORE_CALL nictus_core_get_abi_version(void);

    /** Initializes runtime options with safe defaults. */
    NICTUS_CORE_API void NICTUS_CORE_CALL nictus_core_options_init(NictusCoreOptions *options);

    /**
     * Creates the process-level runtime and its shared D3D11 graphics device.
     *
     * Passing NULL selects automatic adapter selection. The adapter LUID option
     * should be used when the engine has already selected its render adapter.
     * The runtime owns process initialization until every runtime and session
     * using it has been destroyed.
     */
    NICTUS_CORE_API NictusCoreStatus NICTUS_CORE_CALL
    nictus_core_runtime_create(const NictusCoreOptions *options, struct NictusCoreRuntime **out_runtime);

    /** Destroys one runtime handle. Existing sessions retain the runtime. */
    NICTUS_CORE_API void NICTUS_CORE_CALL nictus_core_runtime_destroy(struct NictusCoreRuntime *runtime);

    /**
     * Creates one asynchronous raw media session from typed configuration.
     *
     * Every string pointer and pointer array is read before this function
     * returns. The caller may release the configuration immediately afterward.
     * Readiness, signaling, state, input, and failures arrive through observer.
     */
    NICTUS_CORE_API NictusCoreStatus NICTUS_CORE_CALL
    nictus_core_raw_session_create(const struct NictusCoreRuntime *runtime,
                                   const NictusCoreRawSessionConfig *config,
                                   const NictusCoreOptions *options,
                                   const NictusCoreObserver *observer,
                                   struct NictusCoreRawSession **out_session);

    /**
     * Queues one typed WebRTC signal.
     *
     * Strings in signal are copied before this function returns. Gateway
     * signaling types must be mapped by the application before this call.
     */
    NICTUS_CORE_API NictusCoreStatus NICTUS_CORE_CALL
    nictus_core_raw_session_receive_signal(const struct NictusCoreRawSession *session, const NictusCoreSignal *signal);

    /**
     * Opens one shared BGRA8 or RGBA8 texture as a video slot.
     *
     * `format` is the numeric DXGI format. The shared resource must be a
     * single-slice, single-mip, single-sample texture whose dimensions and
     * format match the arguments. `array_index` must currently be zero.
     *
     * The call waits for the session worker to validate and open the resource.
     * It does not take ownership of shared_handle; the caller may close its
     * copy after this function returns.
     */
    NICTUS_CORE_API NictusCoreStatus NICTUS_CORE_CALL
    nictus_core_raw_session_bind_texture(const struct NictusCoreRawSession *session,
                                         uint64_t slot_id,
                                         uint64_t shared_handle,
                                         uint32_t format,
                                         uint32_t width,
                                         uint32_t height,
                                         uint32_t array_index);

    /**
     * Opens the shared fence used for frame waits and release signals.
     *
     * Binding another fence replaces the previous one. The call waits for the
     * session worker to validate and open the fence and does not take ownership
     * of shared_handle.
     */
    NICTUS_CORE_API NictusCoreStatus NICTUS_CORE_CALL
    nictus_core_raw_session_bind_fence(const struct NictusCoreRawSession *session, uint64_t shared_handle);

    /**
     * Creates or returns the session's D3D11-owned shared fence handle.
     *
     * The returned NT handle stays owned by the session and must not be closed
     * by the caller. An engine can pass it to ID3D12Device::OpenSharedHandle,
     * signal frame-ready values from its D3D12 queue, and poll release values
     * signaled by Core's D3D11 context.
     */
    NICTUS_CORE_API NictusCoreStatus NICTUS_CORE_CALL
    nictus_core_raw_session_shared_fence(const struct NictusCoreRawSession *session, uint64_t *out_handle);

    /**
     * Queues one engine-completed shared texture.
     *
     * release_fence_value must be greater than wait_fence_value. slot_id must
     * identify a successfully bound texture and a fence must already be bound.
     * Core waits for wait_fence_value before conversion and signals
     * release_fence_value before reporting TextureReleased.
     */
    NICTUS_CORE_API NictusCoreStatus NICTUS_CORE_CALL
    nictus_core_raw_session_submit_video(const struct NictusCoreRawSession *session,
                                         uint64_t slot_id,
                                         uint64_t wait_fence_value,
                                         uint64_t release_fence_value,
                                         uint64_t timestamp_ns);

    /**
     * Queues exactly 480 frames of interleaved stereo float32 audio at 48 kHz,
     * one 10 ms block. sample_count must therefore be 960. Samples are clamped
     * to [-1, 1], rounded, and converted to signed 16-bit PCM during the call.
     */
    NICTUS_CORE_API NictusCoreStatus NICTUS_CORE_CALL
    nictus_core_raw_session_submit_audio_f32(const struct NictusCoreRawSession *session,
                                             const float *samples,
                                             uint64_t sample_count,
                                             int64_t timestamp_ms);

    /**
     * Publishes whether the engine currently renders a visible host cursor.
     *
     * The browser uses this state to decide between visible absolute pointer
     * input and captured relative pointer input. An engine-published value is
     * forwarded immediately, and the latest value is resynchronized once per
     * second.
     */
    NICTUS_CORE_API NictusCoreStatus NICTUS_CORE_CALL
    nictus_core_raw_session_set_host_cursor_visible(const struct NictusCoreRawSession *session, uint8_t visible);

    /** Requests asynchronous session closure. */
    NICTUS_CORE_API void NICTUS_CORE_CALL nictus_core_raw_session_close(struct NictusCoreRawSession *session);

    /** Closes the worker and waits for all callbacks before freeing the handle. */
    NICTUS_CORE_API void NICTUS_CORE_CALL nictus_core_raw_session_destroy(struct NictusCoreRawSession *session);

#ifdef __cplusplus
}
#endif

#endif
