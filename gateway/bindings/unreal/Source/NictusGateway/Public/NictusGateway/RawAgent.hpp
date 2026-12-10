/**
 * Nictus gateway Unreal raw C++ wrapper.
 *
 * The wrapper is header-only and owns only native gateway handles. It does not
 * own the WebSocket or other physical transport. Applications feed received
 * bytes into Agent::receive and write chunks from Observer::on_transport_send
 * back to their transport.
 *
 * Gateway internally owns yamux and protorpc multiplexing. One application
 * thread may call receive at a time. Observer callbacks are serialized, but may
 * run on internal gateway threads rather than the thread that submitted work.
 *
 * Event data and transport-send spans are borrowed for the duration of a
 * callback. Copy them before returning when they must outlive the callback.
 */

#ifndef NICTUS_GATEWAY_HPP
#define NICTUS_GATEWAY_HPP
#pragma once

#include <nictus/gateway.h>

#include <cstddef>
#include <cstdint>
#include <memory>
#include <span>
#include <stdexcept>
#include <string_view>
#include <utility>

namespace nictus::gateway
{

using Status = NictusGatewayStatus;
using EventKind = NictusGatewayEventKind;

/**
 * Creation failure for a native gateway handle.
 *
 * Ordinary operations return Status directly. Construction throws because no
 * handle exists yet on which the caller can observe a failure status.
 */
class Exception final : public std::runtime_error
{
  public:
    /**
     * Creates an exception carrying the native creation status.
     */
    explicit Exception(Status status) : std::runtime_error("failed to create Nictus gateway agent"), status_(status)
    {
    }

    /**
     * Returns the status reported by handle creation.
     */
    Status status() const noexcept
    {
        return status_;
    }

  private:
    Status status_;
};

/**
 * Borrowed gateway event valid only during Observer::on_event.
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
     * Returns the operation or stream status associated with the event.
     */
    Status status() const noexcept
    {
        return event_.status;
    }

    /**
     * Returns the request identifier that produced this event.
     */
    std::uint64_t request_id() const noexcept
    {
        return event_.request_id;
    }

    /**
     * Returns the opaque native session token, or zero when not applicable.
     */
    std::uint64_t session_id() const noexcept
    {
        return event_.session_id;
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
     * Interprets the event payload as UTF-8 JSON.
     *
     * The caller must know from EventKind whether the payload is JSON. The
     * returned view is borrowed for the callback lifetime.
     */
    std::string_view json() const noexcept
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
     * Returns the optional borrowed UTF-8 diagnostic message.
     */
    std::string_view message() const noexcept
    {
        if (event_.message == nullptr)
        {
            return {};
        }

        return event_.message;
    }

  private:
    friend class Agent;

    explicit Event(const NictusGatewayEvent &event) : event_(event)
    {
    }

    const NictusGatewayEvent &event_;
};

/**
 * Application callbacks invoked by internal gateway threads.
 *
 * The observer must outlive the Agent that references it. Implementations
 * should return quickly and must marshal UI updates to the application's own
 * thread when necessary.
 */
class Observer
{
  public:
    virtual ~Observer() = default;

    /**
     * Receives one borrowed event.
     *
     * Copy payload bytes or JSON that must be retained after this callback.
     */
    virtual void on_event(const Event &event) = 0;

    /**
     * Enqueues one ordered outbound transport chunk.
     *
     * Return Ok after copying the chunk into the application's WebSocket write
     * queue. Return WouldBlock or QueueFull when no capacity is currently
     * available; gateway retains this exact chunk and later chunks in order
     * until Agent::resume_transport is called.
     *
     * Do not block this callback. A blocked callback stalls gateway control
     * traffic and session lifecycle work.
     */
    virtual Status on_transport_send(std::span<const std::byte> data) = 0;
};

/**
 * Result of an asynchronous request submission.
 */
struct Request
{
    /**
     * Status returned by the local submission call.
     */
    Status status = NictusGatewayStatusInvalidArgument;

    /**
     * Non-zero token used to correlate asynchronous completion events.
     */
    std::uint64_t id = 0;

    /**
     * Returns true when the request was accepted locally.
     *
     * Acceptance does not mean the broker operation completed. Completion is
     * reported later through Observer::on_event.
     */
    explicit operator bool() const noexcept
    {
        return status == NictusGatewayStatusOk && id != 0;
    }
};

/**
 * Owning RAII handle for the native agent.
 */
class Agent final
{
  public:
    /**
     * Creates an agent and installs an application observer.
     *
     * options may be null for library defaults. observer is borrowed and must
     * remain alive until this Agent is destroyed. Construction throws Exception
     * when native handle creation fails.
     */
    Agent(Observer &observer, const NictusGatewayOptions *options = nullptr)
        : callbacks_(std::make_unique<Callbacks>(observer))
    {
        NictusGatewayObserver native = {
            sizeof(NictusGatewayObserver),
            callbacks_.get(),
            on_event,
            on_transport_send,
        };
        const auto status = nictus_gateway_agent_create(options, &native, &handle_);
        if (status != NictusGatewayStatusOk)
        {
            throw Exception(status);
        }
    }

    /**
     * Destroys the native handle and releases all native sessions and requests.
     *
     * Destruction waits for active callbacks and gateway worker shutdown.
     */
    ~Agent()
    {
        if (handle_ != nullptr)
        {
            nictus_gateway_agent_destroy(handle_);
        }
    }

    Agent(const Agent &) = delete;
    Agent &operator=(const Agent &) = delete;

    /**
     * Moves ownership while preserving the native callback context address.
     */
    Agent(Agent &&other) noexcept
        : handle_(std::exchange(other.handle_, nullptr)), callbacks_(std::move(other.callbacks_))
    {
    }

    /**
     * Releases the current handle and takes ownership from other.
     */
    Agent &operator=(Agent &&other) noexcept
    {
        if (this == &other)
        {
            return *this;
        }

        if (handle_ != nullptr)
        {
            nictus_gateway_agent_destroy(handle_);
        }

        handle_ = std::exchange(other.handle_, nullptr);
        callbacks_ = std::move(other.callbacks_);

        return *this;
    }

    /**
     * Starts the native worker and yamux runtime.
     *
     * Call this before feeding transport bytes or submitting requests.
     */
    Status start()
    {
        return nictus_gateway_agent_start(handle_);
    }

    /**
     * Copies one inbound transport chunk into gateway.
     *
     * Calls must be serialized by the application and preserve network receive
     * order. On QueueFull no bytes were accepted; retry the same span before
     * consuming another transport frame.
     */
    Status receive(std::span<const std::byte> data)
    {
        return nictus_gateway_agent_receive(
            handle_, reinterpret_cast<const std::uint8_t *>(data.data()), static_cast<std::uint64_t>(data.size()));
    }

    /**
     * Reports that the application-owned transport reached EOF.
     */
    Status transport_closed()
    {
        return nictus_gateway_agent_transport_closed(handle_);
    }

    /**
     * Closes the agent and waits for active callbacks to finish.
     *
     * This method is idempotent. Do not call it from the same agent's observer
     * callback because close waits for callbacks to return.
     */
    void close() noexcept
    {
        if (handle_ != nullptr)
        {
            nictus_gateway_agent_close(handle_);
        }
    }

    /**
     * Resumes outbound transport delivery after WouldBlock or QueueFull.
     *
     * Call after the application's write queue has capacity. Gateway retries the
     * retained chunk first and preserves order.
     */
    Status resume_transport()
    {
        return nictus_gateway_agent_resume_transport(handle_);
    }

    /**
     * Requests asynchronous cancellation of a request or session stream.
     */
    Status cancel_request(std::uint64_t request_id)
    {
        return nictus_gateway_agent_cancel_request(handle_, request_id);
    }

    /**
     * Submits agent registration.
     *
     * name and capabilities_json are UTF-8 without a trailing NUL requirement.
     * capabilities_json must contain a VideoCapabilities document. The terminal
     * completion event contains {"agentId":"..."}.
     */
    Request register_agent(std::string_view name, std::string_view capabilities_json)
    {
        std::uint64_t id = 0;
        const auto status =
            nictus_gateway_agent_register(handle_,
                                          reinterpret_cast<const std::uint8_t *>(name.data()),
                                          static_cast<std::uint64_t>(name.size()),
                                          reinterpret_cast<const std::uint8_t *>(capabilities_json.data()),
                                          static_cast<std::uint64_t>(capabilities_json.size()),
                                          &id);

        return {status, id};
    }

    /**
     * Submits one registered-agent heartbeat.
     */
    Request send_heartbeat()
    {
        std::uint64_t id = 0;
        const auto status = nictus_gateway_agent_send_heartbeat(handle_, &id);

        return {status, id};
    }

    /**
     * Submits one raw JPEG browser preview.
     */
    Request upload_snapshot(std::span<const std::byte> jpeg)
    {
        std::uint64_t id = 0;
        const auto status = nictus_gateway_agent_upload_snapshot(
            handle_, reinterpret_cast<const std::uint8_t *>(jpeg.data()), static_cast<std::uint64_t>(jpeg.size()), &id);

        return {status, id};
    }

    /**
     * Starts serving console-opened signaling sessions.
     *
     * RequestCompleted means serving is active. Session events follow until
     * StreamClosed is delivered.
     */
    Request serve_sessions()
    {
        std::uint64_t id = 0;
        const auto status = nictus_gateway_agent_serve_sessions(handle_, &id);

        return {status, id};
    }

    /**
     * Enqueues one UTF-8 JSON Signal for an open session.
     *
     * Success means the signal was accepted locally for ordered delivery.
     */
    Status send_signal(std::uint64_t session_id, std::string_view signal_json)
    {
        return nictus_gateway_agent_session_send(handle_,
                                                 session_id,
                                                 reinterpret_cast<const std::uint8_t *>(signal_json.data()),
                                                 static_cast<std::uint64_t>(signal_json.size()));
    }

    /**
     * Requests closure of one session.
     *
     * SessionClosed is delivered asynchronously through the observer.
     */
    Status close_session(std::uint64_t session_id)
    {
        return nictus_gateway_agent_session_close(handle_, session_id);
    }

    /**
     * Returns the opaque native handle for integration with the C ABI.
     *
     * The caller must not destroy the returned handle. It remains owned by this
     * Agent object.
     */
    NictusGatewayAgent *native_handle() noexcept
    {
        return handle_;
    }

  private:
    /**
     * Stable heap-allocated context referenced by the native observer.
     *
     * Agent objects may move, but this allocation does not.
     */
    struct Callbacks
    {
        explicit Callbacks(Observer &observer) : observer(&observer)
        {
        }

        Observer *observer;
    };

    /**
     * Native event thunk.
     *
     * Exceptions are contained here because C++ exceptions must never cross the
     * C ABI callback boundary.
     */
    static void NICTUS_GATEWAY_CALL on_event(void *context, const NictusGatewayEvent *event)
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

    /**
     * Native transport thunk.
     *
     * Exceptions become InternalError so gateway can terminate the transport
     * instead of unwinding through native code.
     */
    static Status NICTUS_GATEWAY_CALL on_transport_send(void *context, const std::uint8_t *data, std::uint64_t size)
    {
        auto &callbacks = *static_cast<Callbacks *>(context);

        try
        {
            const auto bytes = std::span{
                reinterpret_cast<const std::byte *>(data),
                static_cast<std::size_t>(size),
            };

            return callbacks.observer->on_transport_send(bytes);
        }
        catch (...)
        {
            return NictusGatewayStatusInternalError;
        }
    }

    /**
     * Native handle owned by this object.
     */
    NictusGatewayAgent *handle_ = nullptr;

    /**
     * Callback context that must outlive handle_.
     */
    std::unique_ptr<Callbacks> callbacks_;
};

/**
 * Returns options initialized with this header's ABI size and defaults.
 */
inline NictusGatewayOptions default_options() noexcept
{
    NictusGatewayOptions options = NICTUS_GATEWAY_OPTIONS_INIT;

    return options;
}

} // namespace nictus::gateway

#endif
