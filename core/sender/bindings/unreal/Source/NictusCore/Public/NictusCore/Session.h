#pragma once

#include "Containers/Ticker.h"
#include "CoreMinimal.h"
#include "NictusCore/RawCore.hpp"
#include "NictusCore/Runtime.h"
#include "nictus/d3d12-shared-ring.h"

/**
 * Owned, game-thread-safe representation of one native core event.
 */
struct FNictusCoreEvent
{
    nictus::core::EventKind Kind = NictusCoreEventNone;
    nictus::core::Status Status = NictusCoreStatusOk;
    uint64 SlotId = 0;
    TArray<uint8> Data;
    FString Message;
    NictusCoreInputEvent Input = {};
};

DECLARE_MULTICAST_DELEGATE_OneParam(FNictusCoreEventDelegate, const FNictusCoreEvent &);

/**
 * One Unreal media session with native callbacks dispatched on the game thread.
 *
 * Asset and game objects are safe to access from OnEvent. Native callback
 * payloads are copied before they enter the game-thread queue.
 */
class NICTUSCORE_API FNictusCoreSession final : public nictus::core::Observer
{
  public:
    FNictusCoreSession();
    virtual ~FNictusCoreSession() override;

    FNictusCoreSession(const FNictusCoreSession &) = delete;
    FNictusCoreSession &operator=(const FNictusCoreSession &) = delete;

    /**
     * Creates one asynchronous media session from core SessionInfo JSON.
     */
    bool Initialize(FNictusCoreRuntime &Runtime, const FString &ConfigJson, FString &OutError);

    /**
     * Starts local WebRTC offer generation.
     */
    nictus::core::Status Start();

    /**
     * Supplies one UTF-8 JSON core Signal.
     */
    nictus::core::Status ReceiveSignal(const FString &SignalJson);

    /**
     * Creates a shared D3D12 copy ring and binds all slots to core.
     */
    bool InitializeSharedVideo(ID3D12Device *Device, uint32 Width, uint32 Height, FString &OutError);

    /**
     * Copies one engine D3D12 resource into a shared slot and submits it.
     *
     * The source fence value must identify completion of writes on the engine
     * queue. The source remains in SourceState after the copy.
     */
    nictus::core::Status SubmitTexture(ID3D12Resource *Source,
                                       D3D12_RESOURCE_STATES SourceState,
                                       ID3D12Fence *SourceFence,
                                       uint64 SourceFenceValue,
                                       uint64 TimestampNs);

    /**
     * Submits reblocked 48 kHz stereo float32 audio.
     */
    nictus::core::Status SubmitAudio(TArrayView<const float> Samples, int64 TimestampMs);

    /**
     * Requests asynchronous closure.
     */
    void Close();

    /**
     * Game-thread event stream.
     */
    FNictusCoreEventDelegate OnEvent;

    /**
     * Returns the raw native session for advanced integration.
     */
    nictus::core::Session *GetRawSession();

  private:
    virtual void on_event(const nictus::core::Event &Event) override;
    bool Tick(float DeltaTime);
    void DispatchEvents();
    void Shutdown();

    TUniquePtr<nictus::core::Session> RawSession;
    TUniquePtr<nictus::core::native::D3D12SharedRing> SharedRing;
    TQueue<TSharedPtr<FNictusCoreEvent>, EQueueMode::Mpsc> EventQueue;
    FTSTicker::FDelegateHandle TickerHandle;
};
