/**
 * Nictus Core native sender ABI.
 *
 * This API owns WebRTC media sessions. It does not perform engine capture.
 * Unreal Engine and Unity submit shared D3D11-compatible textures that their
 * native adapters have filled from the game's D3D11 or D3D12 render target.
 *
 * Threading
 * ---------
 *
 * Runtime and session methods may be called from the game or render thread.
 * Video and audio submissions are copied or retained and completed on a
 * dedicated session worker.
 *
 * Observer callbacks are serialized and may run on a WebRTC or session worker
 * thread. Payload pointers are borrowed until the callback returns. Engine
 * wrappers must copy events before returning and dispatch them on the game or
 * main thread.
 *
 * Shared video
 * ------------
 *
 * The engine adapter owns a shared texture ring and one shared fence. Register
 * each opened resource once. For every frame:
 *
 * 1. Write or copy the game render target into a free ring slot.
 * 2. Signal the shared fence with wait_fence_value.
 * 3. Call nictus_core_session_submit_video.
 * 4. Wait until release_fence_value is signaled before reusing that slot.
 *
 * TextureReleased reports that core has submitted the release signal. The
 * engine must still wait for the fence value before writing the slot.
 */

#ifndef NICTUS_CORE_H
#define NICTUS_CORE_H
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

/**
 * Binary ABI implemented by this header.
 */
#define NICTUS_CORE_ABI_VERSION 1u

/**
 * JSON schema version implemented by this header.
 */
#define NICTUS_CORE_JSON_API_VERSION 1u

/**
 * Select NictusCoreOptions.adapter_luid_low and adapter_luid_high.
 */
#define NICTUS_CORE_OPTION_USE_ADAPTER_LUID 1u

    /**
     * Result of a local operation or asynchronous session event.
     */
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

    /**
     * Runtime creation options.
     */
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

    /**
     * Kind of event delivered to the application observer.
     */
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

    /**
     * WebRTC connection state encoded as a JSON integer in State event data.
     */
    typedef enum NictusCoreSessionState
    {
        NictusCoreSessionStateNew = 0,
        NictusCoreSessionStateConnecting = 1,
        NictusCoreSessionStateConnected = 2,
        NictusCoreSessionStateDisconnected = 3,
        NictusCoreSessionStateFailed = 4,
        NictusCoreSessionStateClosed = 5,
    } NictusCoreSessionState;

    /**
     * Input event discriminator.
     */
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

    /**
     * How a keyboard event identifies its key.
     */
    typedef enum NictusCoreKeyKind
    {
        NictusCoreKeyNone = 0,
        NictusCoreKeyVirtual = 1,
        NictusCoreKeyScan = 2,
    } NictusCoreKeyKind;

    /**
     * One typed keyboard or mouse event.
     */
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
     */
    typedef struct NictusCoreEvent
    {
        NictusCoreEventKind kind;
        NictusCoreStatus status;
        uint64_t slot_id;
        const uint8_t *data;
        uint64_t data_size;
        const char *message;
        NictusCoreInputEvent input;
        uint64_t reserved[4];
    } NictusCoreEvent;

    struct NictusCoreRuntime;
    struct NictusCoreSession;

    /**
     * Observer installed on one session.
     */
    typedef struct NictusCoreObserver
    {
        uint32_t struct_size;
        void *context;
        void(NICTUS_CORE_CALL *on_event)(void *context, const NictusCoreEvent *event);
    } NictusCoreObserver;

#define NICTUS_CORE_OBSERVER_INIT {sizeof(NictusCoreObserver), NULL, NULL}

#if defined(__cplusplus)
    static_assert(sizeof(NictusCoreStatus) == 4, "NictusCoreStatus must be 32-bit");
    static_assert(sizeof(NictusCoreOptions) == 40, "NictusCoreOptions ABI size mismatch");
    static_assert(sizeof(NictusCoreObserver) == 24, "NictusCoreObserver ABI size mismatch");
    static_assert(sizeof(NictusCoreInputEvent) == 48, "NictusCoreInputEvent ABI size mismatch");
    static_assert(sizeof(NictusCoreEvent) == 120, "NictusCoreEvent ABI size mismatch");
#elif defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
_Static_assert(sizeof(NictusCoreStatus) == 4, "NictusCoreStatus must be 32-bit");
_Static_assert(sizeof(NictusCoreOptions) == 40, "NictusCoreOptions ABI size mismatch");
_Static_assert(sizeof(NictusCoreObserver) == 24, "NictusCoreObserver ABI size mismatch");
_Static_assert(sizeof(NictusCoreInputEvent) == 48, "NictusCoreInputEvent ABI size mismatch");
_Static_assert(sizeof(NictusCoreEvent) == 120, "NictusCoreEvent ABI size mismatch");
#endif

    NICTUS_CORE_API uint32_t NICTUS_CORE_CALL nictus_core_get_abi_version(void);
    NICTUS_CORE_API uint32_t NICTUS_CORE_CALL nictus_core_get_json_api_version(void);
    NICTUS_CORE_API NictusCoreStatus NICTUS_CORE_CALL nictus_core_initialize(void);
    NICTUS_CORE_API void NICTUS_CORE_CALL nictus_core_shutdown(void);
    NICTUS_CORE_API void NICTUS_CORE_CALL nictus_core_options_init(NictusCoreOptions *options);

    NICTUS_CORE_API NictusCoreStatus NICTUS_CORE_CALL
    nictus_core_runtime_create(const NictusCoreOptions *options, struct NictusCoreRuntime **out_runtime);

    NICTUS_CORE_API void NICTUS_CORE_CALL nictus_core_runtime_destroy(struct NictusCoreRuntime *runtime);

    /**
     * Session configuration JSON.
     *
     * session is the core SessionInfo object. audioEnabled selects an outgoing
     * PCM16 track. The engine adapter must provide 48 kHz stereo float32 blocks.
     */
    NICTUS_CORE_API NictusCoreStatus NICTUS_CORE_CALL
    nictus_core_session_create(const struct NictusCoreRuntime *runtime,
                               const uint8_t *config_json,
                               uint64_t config_json_size,
                               const NictusCoreOptions *options,
                               const NictusCoreObserver *observer,
                               struct NictusCoreSession **out_session);

    NICTUS_CORE_API NictusCoreStatus NICTUS_CORE_CALL
    nictus_core_session_start(const struct NictusCoreSession *session);

    /**
     * Copies one UTF-8 JSON Core Signal.
     *
     * This is the core::session::Signal contract. Gateway signaling uses a separate
     * public type and must be adapted by the application before this call.
     */
    NICTUS_CORE_API NictusCoreStatus NICTUS_CORE_CALL
    nictus_core_session_receive_signal(const struct NictusCoreSession *session,
                                       const uint8_t *signal_json,
                                       uint64_t signal_json_size);

    NICTUS_CORE_API NictusCoreStatus NICTUS_CORE_CALL
    nictus_core_session_bind_texture(const struct NictusCoreSession *session,
                                     uint64_t slot_id,
                                     uint64_t shared_handle,
                                     uint32_t format,
                                     uint32_t width,
                                     uint32_t height,
                                     uint32_t array_index);

    NICTUS_CORE_API NictusCoreStatus NICTUS_CORE_CALL
    nictus_core_session_bind_fence(const struct NictusCoreSession *session, uint64_t shared_handle);

    NICTUS_CORE_API NictusCoreStatus NICTUS_CORE_CALL
    nictus_core_session_submit_video(const struct NictusCoreSession *session,
                                     uint64_t slot_id,
                                     uint64_t wait_fence_value,
                                     uint64_t release_fence_value,
                                     uint64_t timestamp_ns);

    /**
     * Submits exactly 480 frames of interleaved stereo float32 at 48 kHz.
     */
    NICTUS_CORE_API NictusCoreStatus NICTUS_CORE_CALL
    nictus_core_session_submit_audio_f32(const struct NictusCoreSession *session,
                                         const float *samples,
                                         uint64_t sample_count,
                                         int64_t timestamp_ms);

    NICTUS_CORE_API void NICTUS_CORE_CALL nictus_core_session_close(struct NictusCoreSession *session);

    /**
     * Waits for the worker and all active callbacks before freeing the handle.
     */
    NICTUS_CORE_API void NICTUS_CORE_CALL nictus_core_session_destroy(struct NictusCoreSession *session);

#ifdef __cplusplus
}
#endif

#endif
