#pragma once

#include "Containers/Ticker.h"
#include "CoreMinimal.h"
#include "NictusCore/RawCore.hpp"
#include "NictusCore/Runtime.h"
#include "nictus/d3d12-shared-ring.h"

/** Video codec selected for one sender session. */
enum class ENictusCoreVideoCodec : uint8
{
    AV1 = NictusCoreVideoCodecAV1,
    AVC = NictusCoreVideoCodecAVC,
    HEVC = NictusCoreVideoCodecHEVC,
};

/** Connection state carried by a session state event. */
enum class ENictusCoreSessionState : uint8
{
    New = NictusCoreSessionStateNew,
    Connecting = NictusCoreSessionStateConnecting,
    Connected = NictusCoreSessionStateConnected,
    Disconnected = NictusCoreSessionStateDisconnected,
    Failed = NictusCoreSessionStateFailed,
    Closed = NictusCoreSessionStateClosed,
};

/** Kind of signaling message. */
enum class ENictusCoreSignalKind : uint8
{
    Offer = NictusCoreSignalOffer,
    Answer = NictusCoreSignalAnswer,
    IceCandidate = NictusCoreSignalIceCandidate,
};

/** Kind of SDP description carried by an offer or answer. */
enum class ENictusCoreDescriptionType : uint8
{
    Offer = NictusCoreDescriptionOffer,
    PrAnswer = NictusCoreDescriptionPrAnswer,
    Answer = NictusCoreDescriptionAnswer,
    Rollback = NictusCoreDescriptionRollback,
};

/** One STUN or TURN server supplied to Core. */
struct FNictusCoreIceServer
{
    TArray<FString> Urls;
    TOptional<FString> Username;
    TOptional<FString> Credential;
};

/** Video configuration for one sender session. */
struct FNictusCoreVideoSettings
{
    ENictusCoreVideoCodec Codec = ENictusCoreVideoCodec::AVC;
    uint32 Width = 1920;
    uint32 Height = 1080;
    uint32 Fps = 60;
    uint32 MinBitrateKbps = 500;
    uint32 BitrateKbps = 12000;
    uint32 MaxBitrateKbps = 12000;
};

/** Metadata and video settings for one session. */
struct FNictusCoreSessionInfo
{
    FString Id;
    FNictusCoreVideoSettings Video;
    TArray<FNictusCoreIceServer> IceServers;
};

/** Complete raw-session creation configuration. */
struct FNictusCoreRawSessionConfig
{
    FNictusCoreSessionInfo Session;
    bool bAudioEnabled = false;
    bool bActiveOffer = false;
};

/** Typed WebRTC signaling message. */
struct FNictusCoreSignal
{
    ENictusCoreSignalKind Kind = ENictusCoreSignalKind::Offer;
    ENictusCoreDescriptionType DescriptionType = ENictusCoreDescriptionType::Offer;
    FString Sdp;
    FString Candidate;
    FString SdpMid;
    uint8 SdpMlineIndex = 0;
};

/** Owned, game-thread-safe copy of one native core event. */
struct FNictusCoreEvent
{
    nictus::core::EventKind Kind = NictusCoreEventNone;
    nictus::core::Status Status = NictusCoreStatusOk;
    uint64 SlotId = 0;
    FString Message;
    NictusCoreInputEvent Input = {};
    ENictusCoreSessionState SessionState = ENictusCoreSessionState::New;
    FNictusCoreSignal Signal;
};

DECLARE_MULTICAST_DELEGATE_OneParam(FNictusCoreEventDelegate, const FNictusCoreEvent &);

/**
 * One source-agnostic media session with game-thread event dispatch.
 *
 * The raw session accepts game-engine-owned video and audio frames. It does not
 * capture the desktop or inject input into the engine. Native callbacks copy
 * borrowed payloads before they enter a thread-safe queue.
 */
class NICTUSCORE_API FNictusCoreRawSession final : public nictus::core::Observer
{
  public:
    FNictusCoreRawSession();
    virtual ~FNictusCoreRawSession() override;

    FNictusCoreRawSession(const FNictusCoreRawSession &) = delete;
    FNictusCoreRawSession &operator=(const FNictusCoreRawSession &) = delete;

    /**
     * Creates one asynchronous raw sender session from typed configuration.
     *
     * The session reports Ready, typed Signal, State, Input, TextureReleased,
     * Error, and Closed through OnEvent.
     */
    bool Initialize(FNictusCoreRuntime &Runtime, const FNictusCoreRawSessionConfig &Config, FString &OutError);

    /** Supplies one typed core signal from the application's signaling path. */
    nictus::core::Status ReceiveSignal(const FNictusCoreSignal &Signal);

    /**
     * Creates a persistent D3D12 shared copy ring and binds every slot to core.
     *
     * Device must belong to the same adapter as the Nictus Core runtime.
     */
    bool InitializeSharedVideo(ID3D12Device *Device, uint32 Width, uint32 Height, FString &OutError);

    /**
     * Copies one Unreal render target into a shared slot and submits it to core.
     *
     * Call from a thread that may record commands on the D3D12 queue. Source is
     * restored to SourceState before the method returns. When
     * OutCompletionFenceValue is non-null and a ring slot was reserved, it
     * receives the fence signaled after the ring finishes reading Source.
     */
    nictus::core::Status SubmitTexture(ID3D12Resource *Source,
                                       D3D12_RESOURCE_STATES SourceState,
                                       ID3D12Fence *SourceFence,
                                       uint64 SourceFenceValue,
                                       uint64 TimestampNs,
                                       uint64 *OutCompletionFenceValue = nullptr);

    /**
     * Returns whether the D3D12 copy queue finished one previous submission.
     *
     * Use the value returned through OutCompletionFenceValue before reusing
     * the source resource passed to SubmitTexture. Callers must synchronize
     * this query with InitializeSharedVideo and Close.
     */
    bool IsTextureFenceComplete(uint64 FenceValue) const;

    /** Submits reblocked 48 kHz stereo float32 audio, exactly 960 samples per call. */
    nictus::core::Status SubmitAudio(TArrayView<const float> Samples, int64 TimestampMs);

    /**
     * Publishes whether the engine currently renders a visible host cursor.
     *
     * Call when cursor visibility changes. The browser uses this state to switch
     * between visible absolute pointer input and captured relative input.
     */
    nictus::core::Status PublishHostCursorVisibility(bool Visible);

    /** Closes the session and waits for the native worker to stop. */
    void Close();

    /** Game-thread event stream. */
    FNictusCoreEventDelegate OnEvent;

    /** Returns the native raw session for advanced integration. */
    nictus::core::RawSession *GetNativeSession();

  private:
    virtual void on_event(const nictus::core::Event &Event) override;
    bool Tick(float DeltaTime);
    void DispatchEvents();
    void Shutdown();

    TUniquePtr<nictus::core::RawSession> RawSession;
    TUniquePtr<nictus::core::native::D3D12SharedRing> SharedRing;
    TQueue<TSharedPtr<FNictusCoreEvent>, EQueueMode::Mpsc> EventQueue;
    FTSTicker::FDelegateHandle TickerHandle;
};
