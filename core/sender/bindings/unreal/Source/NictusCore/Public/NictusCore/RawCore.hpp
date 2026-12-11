/**
 * Raw C++ ownership wrapper for the Nictus Core C ABI.
 *
 * Runtime owns the SDK graphics device. Session owns one WebRTC media session.
 * Observer callbacks are serialized but may run on native worker threads.
 * Borrowed event data is valid only inside Observer::on_event.
 */

#ifndef NICTUS_CORE_HPP
#define NICTUS_CORE_HPP
#pragma once

#include <nictus/core.h>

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

/**
 * Creation failure for a native Nictus Core handle.
 */
class Exception final : public std::runtime_error
{
  public:
    /**
     * Creates an exception carrying the native status.
     */
    explicit Exception(Status status) : std::runtime_error("failed to create Nictus Core handle"), status_(status)
    {
    }

    /**
     * Returns the status reported by creation.
     */
    Status status() const noexcept
    {
        return status_;
    }

  private:
    Status status_;
};

/**
 * Borrowed event valid only during Observer::on_event.
 */
class Event final
{
  public:
    /**
     * Returns the event discriminator.
     */
    EventKind kind() const noexcept
    {
        return event_.kind;
    }

    /**
     * Returns the event status.
     */
    Status status() const noexcept
    {
        return event_.status;
    }

    /**
     * Returns the shared texture slot for TextureReleased events.
     */
    std::uint64_t slot_id() const noexcept
    {
        return event_.slot_id;
    }

    /**
     * Returns the borrowed raw event payload.
     */
    std::span<const std::byte> data() const noexcept
    {
        if (event_.data == nullptr || event_.data_size == 0)
        {
            return {};
        }

        return {
            reinterpret_cast<const std::byte *>(event_.data),
            static_cast<std::size_t>(event_.data_size),
        };
    }

    /**
     * Returns the payload as borrowed UTF-8 text.
     */
    std::string_view text() const noexcept
    {
        const auto bytes = data();
        if (bytes.empty())
        {
            return {};
        }

        return {
            reinterpret_cast<const char *>(bytes.data()),
            bytes.size(),
        };
    }

    /**
     * Returns the borrowed diagnostic message.
     */
    std::string_view message() const noexcept
    {
        if (event_.message == nullptr)
        {
            return {};
        }

        return event_.message;
    }

    /**
     * Returns the typed keyboard or mouse payload.
     */
    const NictusCoreInputEvent &input() const noexcept
    {
        return event_.input;
    }

  private:
    friend class Session;

    explicit Event(const NictusCoreEvent &event) : event_(event)
    {
    }

    const NictusCoreEvent &event_;
};

/**
 * Application callbacks invoked by native session threads.
 */
class Observer
{
  public:
    virtual ~Observer() = default;

    /**
     * Receives one borrowed event.
     */
    virtual void on_event(const Event &event) = 0;
};

/**
 * Owning RAII handle for the process-level SDK runtime.
 */
class Runtime final
{
  public:
    /**
     * Creates a runtime on the default or supplied adapter.
     */
    explicit Runtime(const NictusCoreOptions *options = nullptr)
    {
        const auto status = nictus_core_runtime_create(options, &handle_);
        if (status != NictusCoreStatusOk)
        {
            throw Exception(status);
        }
    }

    /**
     * Destroys the runtime handle. Existing sessions remain valid.
     */
    ~Runtime()
    {
        if (handle_ != nullptr)
        {
            nictus_core_runtime_destroy(handle_);
        }
    }

    Runtime(const Runtime &) = delete;
    Runtime &operator=(const Runtime &) = delete;

    /**
     * Moves runtime ownership.
     */
    Runtime(Runtime &&other) noexcept : handle_(std::exchange(other.handle_, nullptr))
    {
    }

    /**
     * Replaces runtime ownership.
     */
    Runtime &operator=(Runtime &&other) noexcept
    {
        if (this == &other)
        {
            return *this;
        }

        if (handle_ != nullptr)
        {
            nictus_core_runtime_destroy(handle_);
        }

        handle_ = std::exchange(other.handle_, nullptr);

        return *this;
    }

    /**
     * Returns the native runtime handle without transferring ownership.
     */
    NictusCoreRuntime *native_handle() const noexcept
    {
        return handle_;
    }

  private:
    NictusCoreRuntime *handle_ = nullptr;
};

/**
 * Owning RAII handle for one native media session.
 */
class Session final
{
  public:
    /**
     * Creates one asynchronous session.
     */
    Session(const Runtime &runtime,
            std::string_view config_json,
            Observer &observer,
            const NictusCoreOptions *options = nullptr)
        : callbacks_(std::make_unique<Callbacks>(observer))
    {
        NictusCoreObserver native = {
            sizeof(NictusCoreObserver),
            callbacks_.get(),
            on_event,
        };
        const auto status = nictus_core_session_create(runtime.native_handle(),
                                                       reinterpret_cast<const std::uint8_t *>(config_json.data()),
                                                       static_cast<std::uint64_t>(config_json.size()),
                                                       options,
                                                       &native,
                                                       &handle_);
        if (status != NictusCoreStatusOk)
        {
            throw Exception(status);
        }
    }

    /**
     * Closes the worker and releases the native session.
     */
    ~Session()
    {
        if (handle_ != nullptr)
        {
            nictus_core_session_destroy(handle_);
        }
    }

    Session(const Session &) = delete;
    Session &operator=(const Session &) = delete;

    /**
     * Moves session ownership while preserving the callback context address.
     */
    Session(Session &&other) noexcept
        : handle_(std::exchange(other.handle_, nullptr)), callbacks_(std::move(other.callbacks_))
    {
    }

    /**
     * Replaces session ownership.
     */
    Session &operator=(Session &&other) noexcept
    {
        if (this == &other)
        {
            return *this;
        }

        if (handle_ != nullptr)
        {
            nictus_core_session_destroy(handle_);
        }

        handle_ = std::exchange(other.handle_, nullptr);
        callbacks_ = std::move(other.callbacks_);

        return *this;
    }

    /**
     * Starts local offer generation.
     */
    Status start()
    {
        return nictus_core_session_start(handle_);
    }

    /**
     * Supplies one UTF-8 JSON core Signal.
     */
    Status receive_signal(std::string_view signal_json)
    {
        return nictus_core_session_receive_signal(handle_,
                                                  reinterpret_cast<const std::uint8_t *>(signal_json.data()),
                                                  static_cast<std::uint64_t>(signal_json.size()));
    }

    /**
     * Opens one shared texture slot.
     */
    Status bind_texture(std::uint64_t slot_id,
                        std::uint64_t shared_handle,
                        std::uint32_t format,
                        std::uint32_t width,
                        std::uint32_t height,
                        std::uint32_t array_index = 0)
    {
        return nictus_core_session_bind_texture(handle_, slot_id, shared_handle, format, width, height, array_index);
    }

    /**
     * Opens the shared fence used by all texture slots.
     */
    Status bind_fence(std::uint64_t shared_handle)
    {
        return nictus_core_session_bind_fence(handle_, shared_handle);
    }

    /**
     * Submits one engine-completed shared texture.
     */
    Status submit_video(std::uint64_t slot_id,
                        std::uint64_t wait_fence_value,
                        std::uint64_t release_fence_value,
                        std::uint64_t timestamp_ns)
    {
        return nictus_core_session_submit_video(handle_, slot_id, wait_fence_value, release_fence_value, timestamp_ns);
    }

    /**
     * Submits exactly 480 frames of interleaved stereo float32 audio.
     */
    Status submit_audio(std::span<const float> samples, std::int64_t timestamp_ms)
    {
        return nictus_core_session_submit_audio_f32(
            handle_, samples.data(), static_cast<std::uint64_t>(samples.size()), timestamp_ms);
    }

    /**
     * Requests asynchronous closure.
     */
    void close() noexcept
    {
        if (handle_ != nullptr)
        {
            nictus_core_session_close(handle_);
        }
    }

    /**
     * Returns the native session handle without transferring ownership.
     */
    NictusCoreSession *native_handle() const noexcept
    {
        return handle_;
    }

  private:
    struct Callbacks
    {
        explicit Callbacks(Observer &observer) : observer(&observer)
        {
        }

        Observer *observer;
    };

    static void NICTUS_CORE_CALL on_event(void *context, const NictusCoreEvent *event)
    {
        auto &callbacks = *static_cast<Callbacks *>(context);

        try
        {
            callbacks.observer->on_event(Event(*event));
        }
        catch (...)
        {
        }
    }

    NictusCoreSession *handle_ = nullptr;
    std::unique_ptr<Callbacks> callbacks_;
};

/**
 * Returns options with the current ABI size and defaults.
 */
inline NictusCoreOptions default_options() noexcept
{
    NictusCoreOptions options = NICTUS_CORE_OPTIONS_INIT;

    return options;
}

} // namespace nictus::core

#endif
