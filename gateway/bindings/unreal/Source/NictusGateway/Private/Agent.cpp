#include "NictusGateway/Agent.h"

#include "Containers/Ticker.h"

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

FNictusGatewayAgent::FNictusGatewayAgent(FTransportSendHandler InTransportSend)
    : TransportSend(MoveTemp(InTransportSend))
{
}

FNictusGatewayAgent::~FNictusGatewayAgent()
{
    Shutdown();
}

bool FNictusGatewayAgent::Initialize(FString &OutError, const NictusGatewayOptions *Options)
{
    if (RawAgent)
    {
        OutError = TEXT("Nictus gateway agent is already initialized.");

        return false;
    }

    try
    {
        RawAgent = MakeUnique<nictus::gateway::Agent>(*this, Options);
    }
    catch (const std::exception &Exception)
    {
        OutError = TEXT("Failed to create Nictus gateway agent: ") + FString(ANSI_TO_TCHAR(Exception.what()));

        return false;
    }

    const auto Status = RawAgent->start();
    if (Status != NictusGatewayStatusOk)
    {
        OutError = FString::Printf(TEXT("Failed to start Nictus gateway agent: %d"), static_cast<int32>(Status));
        RawAgent.Reset();

        return false;
    }

    TickerHandle = FTSTicker::GetCoreTicker().AddTicker(FTickerDelegate::CreateRaw(this, &FNictusGatewayAgent::Tick));

    return true;
}

nictus::gateway::Status FNictusGatewayAgent::Receive(TArrayView<const uint8> Data)
{
    if (!RawAgent)
    {
        return NictusGatewayStatusInvalidState;
    }

    return RawAgent->receive(
        std::span(reinterpret_cast<const std::byte *>(Data.GetData()), static_cast<size_t>(Data.Num())));
}

nictus::gateway::Status FNictusGatewayAgent::TransportClosed()
{
    return RawAgent ? RawAgent->transport_closed() : NictusGatewayStatusInvalidState;
}

void FNictusGatewayAgent::Close()
{
    Shutdown();
}

nictus::gateway::Status FNictusGatewayAgent::ResumeTransport()
{
    return RawAgent ? RawAgent->resume_transport() : NictusGatewayStatusInvalidState;
}

nictus::gateway::Status FNictusGatewayAgent::CancelRequest(uint64 RequestId)
{
    return RawAgent ? RawAgent->cancel_request(RequestId) : NictusGatewayStatusInvalidState;
}

nictus::gateway::Request FNictusGatewayAgent::Register(const FString &Name, const FString &CapabilitiesJson)
{
    if (!RawAgent)
    {
        return {NictusGatewayStatusInvalidState, 0};
    }

    FTCHARToUTF8 NameUtf8(*Name);
    FTCHARToUTF8 CapabilitiesUtf8(*CapabilitiesJson);

    return RawAgent->register_agent(
        std::string_view(NameUtf8.Get(), static_cast<size_t>(NameUtf8.Length())),
        std::string_view(CapabilitiesUtf8.Get(), static_cast<size_t>(CapabilitiesUtf8.Length())));
}

nictus::gateway::Request FNictusGatewayAgent::SendHeartbeat()
{
    return RawAgent ? RawAgent->send_heartbeat() : nictus::gateway::Request{NictusGatewayStatusInvalidState, 0};
}

nictus::gateway::Request FNictusGatewayAgent::UploadSnapshot(TArrayView<const uint8> Jpeg)
{
    if (!RawAgent)
    {
        return {NictusGatewayStatusInvalidState, 0};
    }

    return RawAgent->upload_snapshot(
        std::span(reinterpret_cast<const std::byte *>(Jpeg.GetData()), static_cast<size_t>(Jpeg.Num())));
}

nictus::gateway::Request FNictusGatewayAgent::ServeSessions()
{
    return RawAgent ? RawAgent->serve_sessions() : nictus::gateway::Request{NictusGatewayStatusInvalidState, 0};
}

nictus::gateway::Status FNictusGatewayAgent::SendSignal(uint64 SessionId, const FString &SignalJson)
{
    if (!RawAgent)
    {
        return NictusGatewayStatusInvalidState;
    }

    FTCHARToUTF8 SignalUtf8(*SignalJson);

    return RawAgent->send_signal(SessionId,
                                 std::string_view(SignalUtf8.Get(), static_cast<size_t>(SignalUtf8.Length())));
}

nictus::gateway::Status FNictusGatewayAgent::CloseSession(uint64 SessionId)
{
    return RawAgent ? RawAgent->close_session(SessionId) : NictusGatewayStatusInvalidState;
}

void FNictusGatewayAgent::on_event(const nictus::gateway::Event &Event)
{
    auto Copy = MakeShared<FNictusGatewayEvent>();
    Copy->Kind = Event.kind();
    Copy->Status = Event.status();
    Copy->RequestId = Event.request_id();
    Copy->SessionId = Event.session_id();
    Copy->Message = Utf8ToFString(Event.message());

    const auto Data = Event.data();
    if (!Data.empty())
    {
        Copy->Data.Append(reinterpret_cast<const uint8 *>(Data.data()), static_cast<int32>(Data.size()));
    }

    EventQueue.Enqueue(Copy);
}

nictus::gateway::Status FNictusGatewayAgent::on_transport_send(std::span<const std::byte> Data)
{
    if (!TransportSend)
    {
        return NictusGatewayStatusInternalError;
    }

    return TransportSend(
        TArrayView<const uint8>(reinterpret_cast<const uint8 *>(Data.data()), static_cast<int32>(Data.size())));
}

bool FNictusGatewayAgent::Tick(float DeltaTime)
{
    DispatchEvents();

    return true;
}

void FNictusGatewayAgent::DispatchEvents()
{
    TSharedPtr<FNictusGatewayEvent> Event;
    while (EventQueue.Dequeue(Event))
    {
        OnEvent.Broadcast(*Event);
    }
}

void FNictusGatewayAgent::Shutdown()
{
    if (TickerHandle.IsValid())
    {
        FTSTicker::GetCoreTicker().RemoveTicker(TickerHandle);
        TickerHandle.Reset();
    }

    if (RawAgent)
    {
        RawAgent->close();
        RawAgent.Reset();
    }
}

nictus::gateway::Agent *FNictusGatewayAgent::GetRawAgent()
{
    return RawAgent.Get();
}
