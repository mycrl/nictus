#include "NictusCore/RawSession.h"

#include <exception>
#include <string>
#include <utility>
#include <vector>

namespace
{

/**
 * Converts Unreal configuration into borrowed UTF-8 storage for one native call.
 */
class FNativeRawSessionConfig final
{
  public:
    explicit FNativeRawSessionConfig(const FNictusCoreRawSessionConfig &Config)
    {
        Id = ToUtf8(Config.Session.Id);
        IceServers.reserve(Config.Session.IceServers.Num());

        for (const FNictusCoreIceServer &Server : Config.Session.IceServers)
        {
            FIceServerStorage Storage;
            Storage.Urls.reserve(Server.Urls.Num());
            for (const FString &Url : Server.Urls)
            {
                Storage.Urls.push_back(ToUtf8(Url));
            }

            Storage.bHasUsername = Server.Username.IsSet();
            if (Storage.bHasUsername)
            {
                Storage.Username = ToUtf8(Server.Username.GetValue());
            }

            Storage.bHasCredential = Server.Credential.IsSet();
            if (Storage.bHasCredential)
            {
                Storage.Credential = ToUtf8(Server.Credential.GetValue());
            }

            IceServers.push_back(std::move(Storage));
        }

        NativeIceServers.resize(IceServers.size());
        for (size_t Index = 0; Index < IceServers.size(); ++Index)
        {
            FIceServerStorage &Storage = IceServers[Index];
            Storage.UrlPointers.reserve(Storage.Urls.size());
            for (const std::string &Url : Storage.Urls)
            {
                Storage.UrlPointers.push_back(Url.c_str());
            }

            NictusCoreIceServer &Native = NativeIceServers[Index];
            Native.urls = Storage.UrlPointers.empty() ? nullptr : Storage.UrlPointers.data();
            Native.urls_size = static_cast<uint64>(Storage.UrlPointers.size());
            Native.username = Storage.bHasUsername ? Storage.Username.c_str() : nullptr;
            Native.credential = Storage.bHasCredential ? Storage.Credential.c_str() : nullptr;
        }

        NativeConfig.session.id = Id.c_str();
        NativeConfig.session.settings.codec =
            static_cast<NictusCoreVideoCodec>(static_cast<int32>(Config.Session.Video.Codec));
        NativeConfig.session.settings.resolution.width = Config.Session.Video.Width;
        NativeConfig.session.settings.resolution.height = Config.Session.Video.Height;
        NativeConfig.session.settings.fps = Config.Session.Video.Fps;
        NativeConfig.session.settings.min_bitrate_kbps = Config.Session.Video.MinBitrateKbps;
        NativeConfig.session.settings.bitrate_kbps = Config.Session.Video.BitrateKbps;
        NativeConfig.session.settings.max_bitrate_kbps = Config.Session.Video.MaxBitrateKbps;
        NativeConfig.session.ice_servers = NativeIceServers.empty() ? nullptr : NativeIceServers.data();
        NativeConfig.session.ice_servers_size = static_cast<uint64>(NativeIceServers.size());
        NativeConfig.audio_enabled = static_cast<uint8>(Config.bAudioEnabled);
        NativeConfig.active_offer = static_cast<uint8>(Config.bActiveOffer);
    }

    const NictusCoreRawSessionConfig *Get() const noexcept
    {
        return &NativeConfig;
    }

  private:
    struct FIceServerStorage
    {
        std::vector<std::string> Urls;
        std::vector<const char *> UrlPointers;
        std::string Username;
        std::string Credential;
        bool bHasUsername = false;
        bool bHasCredential = false;
    };

    static std::string ToUtf8(const FString &Value)
    {
        FTCHARToUTF8 Converter(*Value);

        return std::string(Converter.Get(), static_cast<size_t>(Converter.Length()));
    }

    std::string Id;
    std::vector<FIceServerStorage> IceServers;
    std::vector<NictusCoreIceServer> NativeIceServers;
    NictusCoreRawSessionConfig NativeConfig = {};
};

} // namespace

FNictusCoreRawSession::FNictusCoreRawSession() = default;

FNictusCoreRawSession::~FNictusCoreRawSession()
{
    Shutdown();
}

bool FNictusCoreRawSession::Initialize(FNictusCoreRuntime &Runtime,
                                       const FNictusCoreRawSessionConfig &Config,
                                       FString &OutError)
{
    if (RawSession)
    {
        OutError = TEXT("Nictus Core raw session is already initialized.");

        return false;
    }

    if (Runtime.GetRawRuntime() == nullptr)
    {
        OutError = TEXT("Nictus Core runtime is not initialized.");

        return false;
    }

    FNativeRawSessionConfig NativeConfig(Config);

    try
    {
        RawSession = MakeUnique<nictus::core::RawSession>(*Runtime.GetRawRuntime(), *NativeConfig.Get(), *this);
    }
    catch (const std::exception &Exception)
    {
        OutError = TEXT("Failed to create Nictus Core raw session: ") + FString(UTF8_TO_TCHAR(Exception.what()));

        return false;
    }

    TickerHandle = FTSTicker::GetCoreTicker().AddTicker(FTickerDelegate::CreateRaw(this, &FNictusCoreRawSession::Tick));
    if (!TickerHandle.IsValid())
    {
        Shutdown();
        OutError = TEXT("Failed to register the Nictus Core session ticker.");

        return false;
    }

    return true;
}

nictus::core::Status FNictusCoreRawSession::ReceiveSignal(const FNictusCoreSignal &Signal)
{
    if (!RawSession)
    {
        return NictusCoreStatusInvalidState;
    }

    FTCHARToUTF8 Sdp(*Signal.Sdp);
    FTCHARToUTF8 Candidate(*Signal.Candidate);
    FTCHARToUTF8 SdpMid(*Signal.SdpMid);
    NictusCoreSignal NativeSignal = {};
    NativeSignal.kind = static_cast<NictusCoreSignalKind>(static_cast<int32>(Signal.Kind));
    NativeSignal.description.kind = static_cast<NictusCoreDescriptionType>(static_cast<int32>(Signal.DescriptionType));
    NativeSignal.description.sdp = Sdp.Get();
    NativeSignal.ice_candidate.candidate = Candidate.Get();
    NativeSignal.ice_candidate.sdp_mid = SdpMid.Get();
    NativeSignal.ice_candidate.sdp_mline_index = Signal.SdpMlineIndex;

    return RawSession->receive_signal(NativeSignal);
}

bool FNictusCoreRawSession::InitializeSharedVideo(ID3D12Device *Device, uint32 Width, uint32 Height, FString &OutError)
{
    if (!RawSession)
    {
        OutError = TEXT("Nictus Core raw session is not initialized.");

        return false;
    }

    if (Device == nullptr || Width == 0 || Height == 0)
    {
        OutError = TEXT("A D3D12 device and non-zero video dimensions are required.");

        return false;
    }

    SharedRing = MakeUnique<nictus::core::native::D3D12SharedRing>();
    const HRESULT Result = SharedRing->initialize(Device, Width, Height);
    if (FAILED(Result))
    {
        OutError = FString::Printf(TEXT("Failed to create D3D12 shared texture ring: 0x%08x"), Result);
        SharedRing.Reset();

        return false;
    }

    auto Fence = reinterpret_cast<uint64>(SharedRing->fence_handle());
    auto Status = RawSession->bind_fence(Fence);
    if (Status != NictusCoreStatusOk)
    {
        OutError = FString::Printf(TEXT("Failed to bind shared fence: %d"), static_cast<int32>(Status));
        SharedRing.Reset();
        Close();

        return false;
    }

    for (uint64 Slot = 0; Slot < SharedRing->slot_count(); ++Slot)
    {
        Status = RawSession->bind_texture(Slot,
                                          reinterpret_cast<uint64>(SharedRing->texture_handle(Slot)),
                                          static_cast<uint32>(DXGI_FORMAT_B8G8R8A8_UNORM),
                                          Width,
                                          Height);
        if (Status != NictusCoreStatusOk)
        {
            OutError =
                FString::Printf(TEXT("Failed to bind shared texture slot %llu: %d"), Slot, static_cast<int32>(Status));
            SharedRing.Reset();
            Close();

            return false;
        }
    }

    return true;
}

nictus::core::Status FNictusCoreRawSession::SubmitTexture(ID3D12Resource *Source,
                                                          D3D12_RESOURCE_STATES SourceState,
                                                          ID3D12Fence *SourceFence,
                                                          uint64 SourceFenceValue,
                                                          uint64 TimestampNs,
                                                          uint64 *OutCompletionFenceValue)
{
    if (!RawSession || !SharedRing)
    {
        return NictusCoreStatusInvalidState;
    }

    auto Submission = SharedRing->submit(Source, SourceState, SourceFence, SourceFenceValue, TimestampNs);
    if (!Submission)
    {
        return NictusCoreStatusWouldBlock;
    }

    if (OutCompletionFenceValue != nullptr)
    {
        *OutCompletionFenceValue = Submission->wait_fence_value;
    }

    const auto Status = RawSession->submit_video(
        Submission->slot_id, Submission->wait_fence_value, Submission->release_fence_value, TimestampNs);
    if (Status != NictusCoreStatusOk)
    {
        SharedRing->cancel(Submission->slot_id);
    }

    return Status;
}

bool FNictusCoreRawSession::IsTextureFenceComplete(uint64 FenceValue) const
{
    return SharedRing && SharedRing->is_fence_complete(FenceValue);
}

nictus::core::Status FNictusCoreRawSession::SubmitAudio(TArrayView<const float> Samples, int64 TimestampMs)
{
    if (!RawSession)
    {
        return NictusCoreStatusInvalidState;
    }

    return RawSession->submit_audio(std::span<const float>(Samples.GetData(), static_cast<size_t>(Samples.Num())),
                                    TimestampMs);
}

nictus::core::Status FNictusCoreRawSession::PublishHostCursorVisibility(bool Visible)
{
    if (!RawSession)
    {
        return NictusCoreStatusInvalidState;
    }

    return RawSession->set_host_cursor_visible(Visible);
}

void FNictusCoreRawSession::Close()
{
    Shutdown();
}

void FNictusCoreRawSession::on_event(const nictus::core::Event &Event)
{
    auto Copy = MakeShared<FNictusCoreEvent>();
    Copy->Kind = Event.kind();
    Copy->Status = Event.status();
    Copy->SlotId = Event.slot_id();
    Copy->Input = Event.input();
    Copy->SessionState = static_cast<ENictusCoreSessionState>(static_cast<int32>(Event.state()));

    const auto Message = Event.message();
    if (!Message.empty())
    {
        FUTF8ToTCHAR Converter(Message.data(), static_cast<int32>(Message.size()));
        Copy->Message.AppendChars(Converter.Get(), Converter.Length());
    }

    const auto FromUtf8 = [](const char *Value)
    {
        return Value != nullptr ? FString(UTF8_TO_TCHAR(Value)) : FString();
    };

    const NictusCoreSignal &Signal = Event.signal();
    Copy->Signal.Kind = static_cast<ENictusCoreSignalKind>(static_cast<int32>(Signal.kind));
    Copy->Signal.DescriptionType = static_cast<ENictusCoreDescriptionType>(static_cast<int32>(Signal.description.kind));
    Copy->Signal.Sdp = FromUtf8(Signal.description.sdp);
    Copy->Signal.Candidate = FromUtf8(Signal.ice_candidate.candidate);
    Copy->Signal.SdpMid = FromUtf8(Signal.ice_candidate.sdp_mid);
    Copy->Signal.SdpMlineIndex = Signal.ice_candidate.sdp_mline_index;

    EventQueue.Enqueue(Copy);
}

bool FNictusCoreRawSession::Tick(float DeltaTime)
{
    (void)DeltaTime;
    DispatchEvents();

    return true;
}

void FNictusCoreRawSession::DispatchEvents()
{
    TSharedPtr<FNictusCoreEvent> Event;
    while (EventQueue.Dequeue(Event))
    {
        if (Event->Kind == NictusCoreEventTextureReleased && SharedRing)
        {
            SharedRing->release(Event->SlotId);
        }

        OnEvent.Broadcast(*Event);
    }
}

void FNictusCoreRawSession::Shutdown()
{
    if (TickerHandle.IsValid())
    {
        FTSTicker::GetCoreTicker().RemoveTicker(TickerHandle);
        TickerHandle.Reset();
    }

    if (RawSession)
    {
        RawSession->close();
        RawSession.Reset();
    }
    SharedRing.Reset();
}

nictus::core::RawSession *FNictusCoreRawSession::GetNativeSession()
{
    return RawSession.Get();
}
