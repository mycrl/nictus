#include "NictusCore/Session.h"

namespace
{

FString Utf8ToFString(std::string_view Value)
{
    if (Value.empty())
    {
        return FString();
    }

    FUTF8ToTCHAR Converter(Value.data(), static_cast<int32>(Value.size()));
    FString Result;
    Result.AppendChars(Converter.Get(), Converter.Length());

    return Result;
}

} // namespace

FNictusCoreSession::FNictusCoreSession() = default;

FNictusCoreSession::~FNictusCoreSession()
{
    Shutdown();
}

bool FNictusCoreSession::Initialize(FNictusCoreRuntime &Runtime, const FString &ConfigJson, FString &OutError)
{
    if (RawSession)
    {
        OutError = TEXT("Nictus Core session is already initialized.");

        return false;
    }

    if (Runtime.GetRawRuntime() == nullptr)
    {
        OutError = TEXT("Nictus Core runtime is not initialized.");

        return false;
    }

    FTCHARToUTF8 ConfigUtf8(*ConfigJson);

    try
    {
        RawSession = MakeUnique<nictus::core::Session>(
            *Runtime.GetRawRuntime(),
            std::string_view(ConfigUtf8.Get(), static_cast<size_t>(ConfigUtf8.Length())),
            *this);
    }
    catch (const std::exception &Exception)
    {
        OutError = TEXT("Failed to create Nictus Core session: ") + FString(ANSI_TO_TCHAR(Exception.what()));

        return false;
    }

    TickerHandle = FTSTicker::GetCoreTicker().AddTicker(FTickerDelegate::CreateRaw(this, &FNictusCoreSession::Tick));

    return true;
}

nictus::core::Status FNictusCoreSession::Start()
{
    return RawSession ? RawSession->start() : NictusCoreStatusInvalidState;
}

nictus::core::Status FNictusCoreSession::ReceiveSignal(const FString &SignalJson)
{
    if (!RawSession)
    {
        return NictusCoreStatusInvalidState;
    }

    FTCHARToUTF8 SignalUtf8(*SignalJson);

    return RawSession->receive_signal(std::string_view(SignalUtf8.Get(), static_cast<size_t>(SignalUtf8.Length())));
}

bool FNictusCoreSession::InitializeSharedVideo(ID3D12Device *Device, uint32 Width, uint32 Height, FString &OutError)
{
    if (!RawSession)
    {
        OutError = TEXT("Nictus Core session is not initialized.");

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

            return false;
        }
    }

    return true;
}

nictus::core::Status FNictusCoreSession::SubmitTexture(ID3D12Resource *Source,
                                                       D3D12_RESOURCE_STATES SourceState,
                                                       ID3D12Fence *SourceFence,
                                                       uint64 SourceFenceValue,
                                                       uint64 TimestampNs)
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

    const auto Status = RawSession->submit_video(
        Submission->slot_id, Submission->wait_fence_value, Submission->release_fence_value, TimestampNs);
    if (Status != NictusCoreStatusOk)
    {
        SharedRing->cancel(Submission->slot_id);
    }

    return Status;
}

nictus::core::Status FNictusCoreSession::SubmitAudio(TArrayView<const float> Samples, int64 TimestampMs)
{
    if (!RawSession)
    {
        return NictusCoreStatusInvalidState;
    }

    return RawSession->submit_audio(std::span<const float>(Samples.GetData(), static_cast<size_t>(Samples.Num())),
                                    TimestampMs);
}

void FNictusCoreSession::Close()
{
    Shutdown();
}

void FNictusCoreSession::on_event(const nictus::core::Event &Event)
{
    auto Copy = MakeShared<FNictusCoreEvent>();
    Copy->Kind = Event.kind();
    Copy->Status = Event.status();
    Copy->SlotId = Event.slot_id();
    Copy->Input = Event.input();

    const auto Data = Event.data();
    if (!Data.empty())
    {
        Copy->Data.Append(reinterpret_cast<const uint8 *>(Data.data()), static_cast<int32>(Data.size()));
    }

    const auto Message = Event.message();
    if (!Message.empty())
    {
        Copy->Message = Utf8ToFString(Message);
    }

    EventQueue.Enqueue(Copy);
}

bool FNictusCoreSession::Tick(float DeltaTime)
{
    DispatchEvents();

    return true;
}

void FNictusCoreSession::DispatchEvents()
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

void FNictusCoreSession::Shutdown()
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

nictus::core::Session *FNictusCoreSession::GetRawSession()
{
    return RawSession.Get();
}
