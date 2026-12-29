/**
 * Owning C++ wrapper over the Nictus Core native sender ABI.
 *
 * Runtime owns one shared graphics device. RawSession owns one source-agnostic
 * WebRTC media session fed by application-provided frames. Observer callbacks
 * may run on native worker threads and event payloads are borrowed only for
 * the duration of the callback.
 */

#ifndef NICTUS_CORE_HPP
#define NICTUS_CORE_HPP
#pragma once

#include <nictus.h>

#include <cstddef>
#include <cstdint>
#include <memory>
#include <span>
#include <stdexcept>
#include <string_view>
#include <utility>

namespace nictus::core
{

using Status = NictusCoreStatus;
using EventKind = NictusCoreEventKind;

/** Creation failure for a native Nictus Core handle. */
class Exception final : public std::runtime_error
{
  public:
    /** Creates an exception carrying the native status. */
    explicit Exception(Status status) : std::runtime_error("failed to create Nictus Core handle"), StatusValue(status)
    {
    }

    /** Returns the status reported by creation. */
    Status status() const noexcept
    {
        return StatusValue;
    }

  private:
    Status StatusValue;
};

/** Borrowed event whose payload remains valid only during Observer::on_event. */
class Event final
{
  public:
    /** Returns the event discriminator. */
    EventKind kind() const noexcept
    {
        return EventValue.kind;
    }

    /** Returns the event status. */
    Status status() const noexcept
    {
        return EventValue.status;
    }

    /** Returns the shared texture slot for TextureReleased events. */
    std::uint64_t slot_id() const noexcept
    {
        return EventValue.slot_id;
    }

    /** Returns the borrowed diagnostic message. */
    std::string_view message() const noexcept
    {
        if (EventValue.message == nullptr)
        {
            return {};
        }

        return EventValue.message;
    }

    /** Returns the typed keyboard or mouse event. */
    const NictusCoreInputEvent &input() const noexcept
    {
        return EventValue.input;
    }

    /** Returns the connection state carried by State events. */
    NictusCoreSessionState state() const noexcept
    {
        return EventValue.state;
    }

    /** Returns the typed signal carried by Signal events. */
    const NictusCoreSignal &signal() const noexcept
    {
        return EventValue.signal;
    }

  private:
    friend class RawSession;

    explicit Event(const NictusCoreEvent &event) : EventValue(event)
    {
    }

    const NictusCoreEvent &EventValue;
};

/** Application callbacks invoked by native session threads. */
class Observer
{
  public:
    virtual ~Observer() = default;

    /** Receives one borrowed event. */
    virtual void on_event(const Event &event) = 0;
};

/** Owning RAII handle for the process-level sender runtime. */
class Runtime final
{
  public:
    /**
     * Creates the sender runtime on the requested adapter.
     *
     * Passing nullptr uses automatic adapter selection. Pass an options value
     * with NICTUS_CORE_OPTION_USE_ADAPTER_LUID when the engine adapter is known.
     */
    explicit Runtime(const NictusCoreOptions *options = nullptr)
    {
        if (nictus_core_get_abi_version() != NICTUS_CORE_ABI_VERSION)
        {
            throw Exception(NictusCoreStatusProtocolError);
        }

        const auto status = nictus_core_runtime_create(options, &Handle);
        if (status != NictusCoreStatusOk)
        {
            throw Exception(status);
        }
    }

    /** Destroys this runtime handle. Existing sessions retain the runtime. */
    ~Runtime()
    {
        if (Handle != nullptr)
        {
            nictus_core_runtime_destroy(Handle);
        }
    }

    Runtime(const Runtime &) = delete;
    Runtime &operator=(const Runtime &) = delete;

    /** Moves runtime ownership. */
    Runtime(Runtime &&other) noexcept : Handle(std::exchange(other.Handle, nullptr))
    {
    }

    /** Replaces runtime ownership. */
    Runtime &operator=(Runtime &&other) noexcept
    {
        if (this == &other)
        {
            return *this;
        }

        if (Handle != nullptr)
        {
            nictus_core_runtime_destroy(Handle);
        }

        Handle = std::exchange(other.Handle, nullptr);

        return *this;
    }

    /** Returns the native runtime handle without transferring ownership. */
    NictusCoreRuntime *native_handle() const noexcept
    {
        return Handle;
    }

  private:
    NictusCoreRuntime *Handle = nullptr;
};

/** Owning RAII handle for one asynchronous raw sender session. */
class RawSession final
{
  public:
    /** Creates one asynchronous raw media session. */
    RawSession(const Runtime &runtime,
               const NictusCoreRawSessionConfig &config,
               Observer &observer,
               const NictusCoreOptions *options = nullptr)
        : CallbackContext(std::make_unique<CallbackContextValue>(observer))
    {
        NictusCoreObserver Native = {
            sizeof(NictusCoreObserver),
            CallbackContext.get(),
            on_event,
        };
        const auto status = nictus_core_raw_session_create(runtime.native_handle(), &config, options, &Native, &Handle);
        if (status != NictusCoreStatusOk)
        {
            throw Exception(status);
        }
    }

    /** Closes the worker and releases the native session. */
    ~RawSession()
    {
        if (Handle != nullptr)
        {
            nictus_core_raw_session_destroy(Handle);
        }
    }

    RawSession(const RawSession &) = delete;
    RawSession &operator=(const RawSession &) = delete;

    /** Moves session ownership while preserving the callback context address. */
    RawSession(RawSession &&other) noexcept
        : Handle(std::exchange(other.Handle, nullptr)), CallbackContext(std::move(other.CallbackContext))
    {
    }

    /** Replaces session ownership. */
    RawSession &operator=(RawSession &&other) noexcept
    {
        if (this == &other)
        {
            return *this;
        }

        if (Handle != nullptr)
        {
            nictus_core_raw_session_destroy(Handle);
        }

        Handle = std::exchange(other.Handle, nullptr);
        CallbackContext = std::move(other.CallbackContext);

        return *this;
    }

    /** Supplies one typed core signal. */
    Status receive_signal(const NictusCoreSignal &signal)
    {
        return nictus_core_raw_session_receive_signal(Handle, &signal);
    }

    /** Opens one shared texture slot. */
    Status bind_texture(std::uint64_t slot_id,
                        std::uint64_t shared_handle,
                        std::uint32_t format,
                        std::uint32_t width,
                        std::uint32_t height,
                        std::uint32_t array_index = 0)
    {
        return nictus_core_raw_session_bind_texture(Handle, slot_id, shared_handle, format, width, height, array_index);
    }

    /** Opens the shared fence used by every texture slot. */
    Status bind_fence(std::uint64_t shared_handle)
    {
        return nictus_core_raw_session_bind_fence(Handle, shared_handle);
    }

    /** Returns the session-owned D3D11 shared fence NT handle. */
    Status shared_fence(std::uint64_t &out_handle)
    {
        return nictus_core_raw_session_shared_fence(Handle, &out_handle);
    }

    /** Submits one engine-completed shared texture. */
    Status submit_video(std::uint64_t slot_id,
                        std::uint64_t wait_fence_value,
                        std::uint64_t release_fence_value,
                        std::uint64_t timestamp_ns)
    {
        return nictus_core_raw_session_submit_video(
            Handle, slot_id, wait_fence_value, release_fence_value, timestamp_ns);
    }

    /** Submits exactly 480 frames of interleaved stereo float32 audio. */
    Status submit_audio(std::span<const float> samples, std::int64_t timestamp_ms)
    {
        return nictus_core_raw_session_submit_audio_f32(
            Handle, samples.data(), static_cast<std::uint64_t>(samples.size()), timestamp_ms);
    }

    /** Publishes whether the engine currently renders a host cursor. */
    Status set_host_cursor_visible(bool visible)
    {
        return nictus_core_raw_session_set_host_cursor_visible(Handle, static_cast<std::uint8_t>(visible));
    }

    /** Requests asynchronous closure. */
    void close() noexcept
    {
        if (Handle != nullptr)
        {
            nictus_core_raw_session_close(Handle);
        }
    }

    /** Returns the native session handle without transferring ownership. */
    NictusCoreRawSession *native_handle() const noexcept
    {
        return Handle;
    }

  private:
    struct CallbackContextValue
    {
        explicit CallbackContextValue(Observer &observer) : ObserverValue(&observer)
        {
        }

        Observer *ObserverValue;
    };

    static void NICTUS_CORE_CALL on_event(void *context, const NictusCoreEvent *event)
    {
        auto &Callbacks = *static_cast<CallbackContextValue *>(context);

        try
        {
            Callbacks.ObserverValue->on_event(Event(*event));
        }
        catch (...)
        {
        }
    }

    NictusCoreRawSession *Handle = nullptr;
    std::unique_ptr<CallbackContextValue> CallbackContext;
};

/** Returns options initialized with the current ABI defaults. */
inline NictusCoreOptions default_options() noexcept
{
    NictusCoreOptions Options = NICTUS_CORE_OPTIONS_INIT;

    return Options;
}

} // namespace nictus::core

#endif
