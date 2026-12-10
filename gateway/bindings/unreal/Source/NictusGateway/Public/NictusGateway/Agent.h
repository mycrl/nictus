#pragma once

#include "Containers/Ticker.h"
#include "CoreMinimal.h"
#include "NictusGateway/RawAgent.hpp"

/**
 * Owned, game-thread-safe representation of one native gateway event.
 *
 * Native callback payloads are borrowed. This type copies JSON, diagnostics, and
 * raw data before the callback returns.
 */
struct FNictusGatewayEvent
{
    nictus::gateway::EventKind Kind = NictusGatewayEventNone;
    nictus::gateway::Status Status = NictusGatewayStatusOk;
    uint64 RequestId = 0;
    uint64 SessionId = 0;
    TArray<uint8> Data;
    FString Message;
};

DECLARE_MULTICAST_DELEGATE_OneParam(FNictusGatewayEventDelegate, const FNictusGatewayEvent &);

/**
 * Unreal-facing agent gateway handle.
 *
 * Construction and request submission may occur on any thread. Events are
 * copied from native callbacks into an MPSC queue and broadcast on the game
 * thread by the core ticker. Transport send callbacks are invoked immediately on
 * an internal native thread and must only enqueue bytes for the WebSocket writer.
 */
class NICTUSGATEWAY_API FNictusGatewayAgent final : public nictus::gateway::Observer
{
  public:
    using FTransportSendHandler = TFunction<nictus::gateway::Status(TArrayView<const uint8>)>;

    /**
     * Creates a non-initialized Unreal agent facade.
     *
     * TransportSendHandler is copied and may be called from a native gateway
     * thread. It must preserve chunk order and return WouldBlock or QueueFull
     * when the transport write queue is full.
     */
    explicit FNictusGatewayAgent(FTransportSendHandler TransportSendHandler);

    virtual ~FNictusGatewayAgent() override;

    FNictusGatewayAgent(const FNictusGatewayAgent &) = delete;
    FNictusGatewayAgent &operator=(const FNictusGatewayAgent &) = delete;

    /**
     * Creates and starts the native agent.
     *
     * Returns false and fills OutError when native creation or start fails.
     */
    bool Initialize(FString &OutError, const NictusGatewayOptions *Options = nullptr);

    /**
     * Copies one inbound transport frame into gateway.
     */
    nictus::gateway::Status Receive(TArrayView<const uint8> Data);

    /**
     * Reports transport EOF.
     */
    nictus::gateway::Status TransportClosed();

    /**
     * Closes the native handle and stops event dispatch.
     */
    void Close();

    /**
     * Resumes outbound delivery after WouldBlock or QueueFull.
     */
    nictus::gateway::Status ResumeTransport();

    /**
     * Requests asynchronous cancellation of a request.
     */
    nictus::gateway::Status CancelRequest(uint64 RequestId);

    /**
     * Submits agent registration.
     */
    nictus::gateway::Request Register(const FString &Name, const FString &CapabilitiesJson);

    /**
     * Submits one heartbeat.
     */
    nictus::gateway::Request SendHeartbeat();

    /**
     * Submits one JPEG preview.
     */
    nictus::gateway::Request UploadSnapshot(TArrayView<const uint8> Jpeg);

    /**
     * Starts serving console-opened sessions.
     */
    nictus::gateway::Request ServeSessions();

    /**
     * Sends one JSON Signal into an open session.
     */
    nictus::gateway::Status SendSignal(uint64 SessionId, const FString &SignalJson);

    /**
     * Requests closure of one session.
     */
    nictus::gateway::Status CloseSession(uint64 SessionId);

    /**
     * Game-thread event stream.
     */
    FNictusGatewayEventDelegate OnEvent;

    /**
     * Returns the raw wrapper for advanced low-level operations.
     */
    nictus::gateway::Agent *GetRawAgent();

  private:
    virtual void on_event(const nictus::gateway::Event &Event) override;
    virtual nictus::gateway::Status on_transport_send(std::span<const std::byte> Data) override;

    bool Tick(float DeltaTime);
    void DispatchEvents();
    void Shutdown();

    FTransportSendHandler TransportSend;
    TUniquePtr<nictus::gateway::Agent> RawAgent;
    TQueue<TSharedPtr<FNictusGatewayEvent>, EQueueMode::Mpsc> EventQueue;
    FTSTicker::FDelegateHandle TickerHandle;
};
