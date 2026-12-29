#include "NictusAgentBridge/Bridge.h"

#include <nictus_agent_bridge.h>

#include <cstdio>
#include <string>

#include "BridgeProtocol.h"
#include "Containers/Ticker.h"

DEFINE_LOG_CATEGORY_STATIC(LogNictusAgentBridge, Log, All);

namespace
{

FString FromUtf8(const char *Data, size_t Size)
{
    if (Data == nullptr || Size == 0)
    {
        return FString();
    }

    FUTF8ToTCHAR Converter(Data, static_cast<int32>(Size));

    return FString(Converter.Length(), Converter.Get());
}

FString FromUtf8(const char *Value)
{
    return Value != nullptr ? FString(UTF8_TO_TCHAR(Value)) : FString();
}

std::string ToUtf8(const FString &Value)
{
    FTCHARToUTF8 Converter(*Value);

    return std::string(Converter.Get(), static_cast<size_t>(Converter.Length()));
}

} // namespace

struct FNictusAgentBridge::FImpl final
{
    explicit FImpl(FNictusAgentBridge *InOwner) : Owner(InOwner)
    {
    }

    ~FImpl()
    {
        Stop();
    }

    bool Start(FNictusCoreRuntime &InRuntime, FNictusAgentSessionInitializer InInitializer, FString &OutError)
    {
        if (bRunning)
        {
            OutError = TEXT("Nictus Agent bridge is already running.");

            return false;
        }

        if (InRuntime.GetRawRuntime() == nullptr)
        {
            OutError = TEXT("Nictus Core runtime is not initialized.");

            return false;
        }

        if (!InInitializer)
        {
            OutError = TEXT("A session initializer is required.");

            return false;
        }

        if (nictus_agent_bridge_get_abi_version() != NICTUS_AGENT_BRIDGE_ABI_VERSION)
        {
            OutError = TEXT("The Nictus Agent bridge library has an incompatible ABI version.");

            return false;
        }

        NictusAgentBridgeClient *NewClient = nullptr;
        if (nictus_agent_bridge_client_create(&NewClient) != NictusAgentBridgeStatusOk || NewClient == nullptr)
        {
            OutError = TEXT("Failed to start the Nictus Agent bridge worker.");

            return false;
        }

        Client = NewClient;
        Runtime = &InRuntime;
        SessionInitializer = MoveTemp(InInitializer);
        bDisconnected = false;
        bConnected = false;
        bDisconnectReported = false;
        PendingDisconnectReason.Empty();
        bRunning = true;

        TickerHandle = FTSTicker::GetCoreTicker().AddTicker(FTickerDelegate::CreateRaw(this, &FImpl::Tick));
        if (!TickerHandle.IsValid())
        {
            OutError = TEXT("Failed to register the Nictus Agent bridge ticker.");
            Stop();

            return false;
        }

        return true;
    }

    void Stop()
    {
        if (!bRunning && Client == nullptr && Sessions.IsEmpty())
        {
            return;
        }

        bRunning = false;
        if (TickerHandle.IsValid())
        {
            FTSTicker::GetCoreTicker().RemoveTicker(TickerHandle);
            TickerHandle.Reset();
        }

        if (Client != nullptr)
        {
            nictus_agent_bridge_client_destroy(Client);
            Client = nullptr;
        }

        CloseAllSessions();
        PendingReleaseSessions.Reset();
        Runtime = nullptr;
        SessionInitializer = nullptr;
        bConnected = false;
        PendingDisconnectReason.Empty();
        bDisconnectReported = false;
    }

    bool IsConnected() const
    {
        return bConnected;
    }

    FNictusCoreRawSession *FindSession(const FString &SessionId) const
    {
        const TUniquePtr<FNictusCoreRawSession> *Found = Sessions.Find(SessionId);

        return Found != nullptr ? Found->Get() : nullptr;
    }

    bool Tick(float DeltaTime)
    {
        (void)DeltaTime;

        if (!bRunning || Client == nullptr || bDisconnected)
        {
            return false;
        }

        for (;;)
        {
            NictusAgentBridgeEvent Event = {};
            const NictusAgentBridgeStatus Status = nictus_agent_bridge_client_poll(Client, &Event, 0);
            if (Status == NictusAgentBridgeStatusTimeout)
            {
                break;
            }

            if (Status == NictusAgentBridgeStatusClosed)
            {
                ReportDisconnected(TEXT("The Agent bridge closed."));

                break;
            }

            if (Status != NictusAgentBridgeStatusOk)
            {
                ReportDisconnected(TEXT("Failed to poll the Agent bridge."));

                break;
            }

            std::fprintf(stderr,
                         "[NictusAgentBridge] polled event kind=%d size=%zu\n",
                         static_cast<int>(Event.kind),
                         Event.payload_size);
            HandleEvent(Event);
            nictus_agent_bridge_event_free(&Event);

            if (bDisconnected)
            {
                break;
            }
        }

        if (!PendingDisconnectReason.IsEmpty())
        {
            const FString Reason = MoveTemp(PendingDisconnectReason);
            PendingDisconnectReason.Empty();
            ReportDisconnected(Reason);

            return false;
        }

        ReleaseClosedSessions();

        return !bDisconnected;
    }

    void HandleEvent(const NictusAgentBridgeEvent &Event)
    {
        const FString Payload = FromUtf8(Event.payload, Event.payload_size);

        switch (Event.kind)
        {
        case NictusAgentBridgeEventStart:
            OpenSession(Payload);
            break;
        case NictusAgentBridgeEventSignal:
            ReceiveSignal(Payload);
            break;
        case NictusAgentBridgeEventState:
            UE_LOG(LogNictusAgentBridge, Log, TEXT("Agent reported session state: %s"), *Payload);
            break;
        case NictusAgentBridgeEventError:
            UE_LOG(LogNictusAgentBridge, Warning, TEXT("Agent bridge error: %s"), *Payload);
            break;
        case NictusAgentBridgeEventClosed:
            ReportDisconnected(Payload.IsEmpty() ? TEXT("The Agent bridge closed.") : Payload);
            break;
        default:
            UE_LOG(LogNictusAgentBridge, Warning, TEXT("Ignored an unknown Agent bridge event."));
            break;
        }
    }

    void OpenSession(const FString &ConfigJson)
    {
        if (!Sessions.IsEmpty())
        {
            RejectStart(TEXT("A bridge session is already open."));

            return;
        }

        FNictusCoreRawSessionConfig Config;
        FString Error;
        if (!FBridgeProtocol::ParseSessionConfig(ConfigJson, Config, Error))
        {
            RejectStart(Error);

            return;
        }

        const FString SessionId = Config.Session.Id;
        TUniquePtr<FNictusCoreRawSession> Session = MakeUnique<FNictusCoreRawSession>();
        if (!Session->Initialize(*Runtime, Config, Error))
        {
            RejectStart(Error);

            return;
        }

        Session->OnEvent.AddLambda(
            [this, SessionId](const FNictusCoreEvent &Event)
            {
                HandleCoreEvent(SessionId, Event);
            });

        FNictusCoreRawSession *SessionPointer = Session.Get();
        if (!SessionInitializer(SessionId, Config, *SessionPointer, Error))
        {
            SessionPointer->Close();
            RejectStart(Error.IsEmpty() ? TEXT("The game rejected the bridge session.") : Error);

            return;
        }

        Sessions.Add(SessionId, MoveTemp(Session));
        if (!CompleteStart(true, FString()))
        {
            CloseOwnedSession(SessionId);
            ReportDisconnected(TEXT("The Agent bridge disconnected during session startup."));

            return;
        }

        bConnected = true;
    }

    void RejectStart(const FString &Error)
    {
        CompleteStart(false, Error);
        ReportDisconnected(Error);
    }

    bool CompleteStart(bool bAccepted, const FString &Error)
    {
        if (Client == nullptr)
        {
            return false;
        }

        const std::string Utf8Error = ToUtf8(Error);
        return nictus_agent_bridge_client_start_result(
                   Client, static_cast<uint8>(bAccepted), bAccepted ? nullptr : Utf8Error.c_str()) ==
               NictusAgentBridgeStatusOk;
    }

    void ReceiveSignal(const FString &SignalJson)
    {
        if (Sessions.Num() != 1)
        {
            UE_LOG(LogNictusAgentBridge, Warning, TEXT("Ignored a signal without a live bridge session."));

            return;
        }

        FNictusCoreSignal Signal;
        FString Error;
        if (!FBridgeProtocol::ParseSignal(SignalJson, Signal, Error))
        {
            UE_LOG(LogNictusAgentBridge, Warning, TEXT("Ignored an invalid bridge signal: %s"), *Error);

            return;
        }

        FNictusCoreRawSession *Session = Sessions.begin()->Value.Get();
        const nictus::core::Status Status = Session->ReceiveSignal(Signal);
        if (Status != NictusCoreStatusOk)
        {
            UE_LOG(LogNictusAgentBridge,
                   Warning,
                   TEXT("Core rejected a bridge signal with status %d."),
                   static_cast<int32>(Status));
        }
    }

    void HandleCoreEvent(const FString &SessionId, const FNictusCoreEvent &Event)
    {
        if (Client == nullptr)
        {
            return;
        }

        switch (Event.Kind)
        {
        case NictusCoreEventSignal:
            std::fprintf(
                stderr, "[NictusAgentBridge] core event signal kind=%d\n", static_cast<int>(Event.Signal.Kind));
            SendCoreSignal(Event.Signal);
            break;
        case NictusCoreEventState:
            std::fprintf(stderr, "[NictusAgentBridge] core event state=%d\n", static_cast<int>(Event.SessionState));
            if (nictus_agent_bridge_client_send_state(Client, static_cast<uint32>(Event.SessionState)) ==
                NictusAgentBridgeStatusClosed)
            {
                RequestDisconnect(TEXT("The Agent bridge closed before session state could be sent."));
            }
            break;
        case NictusCoreEventError:
            std::fprintf(stderr, "[NictusAgentBridge] core event error\n");
            SendCoreError(Event.Message);
            break;
        case NictusCoreEventClosed:
            std::fprintf(stderr, "[NictusAgentBridge] core event closed\n");
            if (nictus_agent_bridge_client_send_state(Client, static_cast<uint32>(ENictusCoreSessionState::Closed)) ==
                NictusAgentBridgeStatusClosed)
            {
                RequestDisconnect(TEXT("The Agent bridge closed before session closure could be sent."));
            }

            PendingReleaseSessions.AddUnique(SessionId);
            break;
        default:
            break;
        }
    }

    void SendCoreSignal(const FNictusCoreSignal &Signal)
    {
        FString Json;
        FString Error;
        if (!FBridgeProtocol::EncodeSignal(Signal, Json, Error))
        {
            UE_LOG(LogNictusAgentBridge, Warning, TEXT("%s"), *Error);

            return;
        }

        const std::string Utf8Json = ToUtf8(Json);
        if (nictus_agent_bridge_client_send_signal(Client, Utf8Json.c_str()) == NictusAgentBridgeStatusClosed)
        {
            RequestDisconnect(TEXT("The Agent bridge closed before a Core signal could be sent."));
        }
    }

    void SendCoreError(const FString &Message)
    {
        const std::string Utf8Message = ToUtf8(Message);
        if (nictus_agent_bridge_client_send_error(Client, Utf8Message.c_str()) == NictusAgentBridgeStatusClosed)
        {
            RequestDisconnect(TEXT("The Agent bridge closed before a Core error could be sent."));
        }
    }

    void RequestDisconnect(const FString &Reason)
    {
        if (PendingDisconnectReason.IsEmpty())
        {
            PendingDisconnectReason = Reason;
        }
    }

    void ReleaseClosedSessions()
    {
        for (const FString &SessionId : PendingReleaseSessions)
        {
            CloseOwnedSession(SessionId);
        }

        PendingReleaseSessions.Reset();
    }

    void ReportDisconnected(const FString &Reason)
    {
        if (bDisconnected)
        {
            return;
        }

        bDisconnected = true;
        bConnected = false;
        PendingDisconnectReason.Empty();
        CloseAllSessions();
        PendingReleaseSessions.Reset();

        if (!bDisconnectReported)
        {
            bDisconnectReported = true;

            if (Owner != nullptr)
            {
                Owner->OnDisconnected.Broadcast(Reason.IsEmpty() ? TEXT("The Agent connection closed.") : Reason);
            }
        }
    }

    void CloseOwnedSession(const FString &SessionId)
    {
        TUniquePtr<FNictusCoreRawSession> Session;
        if (!Sessions.RemoveAndCopyValue(SessionId, Session))
        {
            return;
        }

        if (Owner != nullptr)
        {
            Owner->OnSessionClosed.Broadcast(SessionId, Session.Get());
        }

        Session->Close();
    }

    void CloseAllSessions()
    {
        TArray<FString> SessionIds;
        Sessions.GetKeys(SessionIds);

        for (const FString &SessionId : SessionIds)
        {
            CloseOwnedSession(SessionId);
        }
    }

    FNictusAgentBridge *Owner = nullptr;
    FNictusCoreRuntime *Runtime = nullptr;
    FNictusAgentSessionInitializer SessionInitializer;
    NictusAgentBridgeClient *Client = nullptr;
    FTSTicker::FDelegateHandle TickerHandle;
    TMap<FString, TUniquePtr<FNictusCoreRawSession>> Sessions;
    TArray<FString> PendingReleaseSessions;
    FString PendingDisconnectReason;
    bool bRunning = false;
    bool bConnected = false;
    bool bDisconnected = false;
    bool bDisconnectReported = false;
};

FNictusAgentBridge::FNictusAgentBridge() : Impl(MakeUnique<FImpl>(this))
{
}

FNictusAgentBridge::~FNictusAgentBridge() = default;

bool FNictusAgentBridge::Start(FNictusCoreRuntime &Runtime,
                               FNictusAgentSessionInitializer Initializer,
                               FString &OutError)
{
    return Impl->Start(Runtime, MoveTemp(Initializer), OutError);
}

void FNictusAgentBridge::Stop()
{
    Impl->Stop();
}

bool FNictusAgentBridge::IsConnected() const
{
    return Impl->IsConnected();
}

FNictusCoreRawSession *FNictusAgentBridge::FindSession(const FString &SessionId) const
{
    return Impl->FindSession(SessionId);
}
