#include "NictusAgentBridge/Bridge.h"

#include <atomic>
#include <exception>
#include <thread>
#include <utility>

#include "BridgeProtocol.h"
#include "BridgeTransport.h"
#include "Containers/Ticker.h"
#include "HAL/Event.h"
#include "HAL/PlatformProcess.h"

#undef GetEnvironmentVariable

namespace
{

constexpr uint32 InfiniteTimeoutMs = 0xffffffffu;
constexpr TCHAR PluginHelloId[] = TEXT("nictus-plugin-hello");

constexpr int32 RpcParseError = -32700;
constexpr int32 RpcInvalidRequest = -32600;
constexpr int32 RpcMethodNotFound = -32601;
constexpr int32 RpcInvalidParams = -32602;
constexpr int32 RpcApplicationError = -32000;

enum class EBridgeCommandKind : uint8
{
    OpenSession,
    SignalSession,
    CloseSession,
    ReleaseClosedSession,
};

struct FBridgeCommand final
{
    EBridgeCommandKind Kind = EBridgeCommandKind::OpenSession;
    TSharedPtr<FJsonValue> ResponseId;
    FString SessionId;
    FNictusCoreRawSessionConfig SessionConfig;
    FNictusCoreSignal Signal;
};

struct FBridgeDisconnectedEvent final
{
    FString Reason;
};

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

    bool Start(FNictusCoreRuntime &InRuntime,
               const FNictusAgentBridgeConfig &InConfig,
               FNictusAgentSessionInitializer InInitializer,
               FString &OutError)
    {
        if (bRunning.load())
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

        FString PipeName = InConfig.PipeName;
        PipeName.TrimStartAndEndInline();
        if (PipeName.IsEmpty() || InConfig.Token.IsEmpty())
        {
            OutError = TEXT("A Named Pipe name and one-time token are required.");

            return false;
        }

        if (InConfig.ConnectTimeoutMs == 0u || InConfig.ConnectTimeoutMs == InfiniteTimeoutMs)
        {
            OutError = TEXT("The Agent bridge connection timeout must be finite and greater than zero.");

            return false;
        }

        Runtime = &InRuntime;
        Config = InConfig;
        Config.PipeName = MoveTemp(PipeName);
        SessionInitializer = MoveTemp(InInitializer);
        Pipe = MakeUnique<FNamedPipeClient>();
        OutgoingEvent = FPlatformProcess::GetSynchEventFromPool(false);
        WriterStartEvent = FPlatformProcess::GetSynchEventFromPool(true);
        if (OutgoingEvent == nullptr || WriterStartEvent == nullptr)
        {
            OutError = TEXT("Failed to create Nictus Agent bridge synchronization events.");
            ReturnEvents();
            Pipe.Reset();
            Runtime = nullptr;
            SessionInitializer = nullptr;

            return false;
        }

        TickerHandle = FTSTicker::GetCoreTicker().AddTicker(FTickerDelegate::CreateRaw(this, &FImpl::Tick));
        if (!TickerHandle.IsValid())
        {
            OutError = TEXT("Failed to register the Nictus Agent bridge ticker.");
            ReturnEvents();
            Pipe.Reset();
            Runtime = nullptr;
            SessionInitializer = nullptr;

            return false;
        }

        bConnected.store(false);
        bDisconnectReported.store(false);
        bRunning.store(true);

        try
        {
            ReaderThread = std::thread(&FImpl::RunReader, this);
            WriterThread = std::thread(&FImpl::RunWriter, this);
        }
        catch (const std::exception &Exception)
        {
            OutError =
                TEXT("Failed to start the Nictus Agent bridge worker: ") + FString(ANSI_TO_TCHAR(Exception.what()));
            Stop();

            return false;
        }

        return true;
    }

    void Stop()
    {
        if (!bRunning.exchange(false) && !ReaderThread.joinable() && !WriterThread.joinable() && Pipe == nullptr)
        {
            return;
        }

        if (Pipe)
        {
            Pipe->RequestStop();
        }

        if (OutgoingEvent != nullptr)
        {
            OutgoingEvent->Trigger();
        }

        if (WriterStartEvent != nullptr)
        {
            WriterStartEvent->Trigger();
        }

        if (WriterThread.joinable())
        {
            WriterThread.join();
        }

        if (ReaderThread.joinable())
        {
            ReaderThread.join();
        }

        if (TickerHandle.IsValid())
        {
            FTSTicker::GetCoreTicker().RemoveTicker(TickerHandle);
            TickerHandle.Reset();
        }

        ClearPendingCommands();
        CloseAllSessions();
        bConnected.store(false);

        TSharedPtr<TArray<uint8>> PendingPayload;
        while (OutgoingQueue.Dequeue(PendingPayload))
        {
        }

        TSharedPtr<FBridgeDisconnectedEvent> PendingDisconnect;
        while (DisconnectQueue.Dequeue(PendingDisconnect))
        {
        }

        Pipe.Reset();
        ReturnEvents();
        Runtime = nullptr;
        SessionInitializer = nullptr;
    }

    bool IsConnected() const
    {
        return bConnected.load();
    }

    FNictusCoreRawSession *FindSession(const FString &SessionId) const
    {
        const TUniquePtr<FNictusCoreRawSession> *Found = Sessions.Find(SessionId);

        return Found != nullptr ? Found->Get() : nullptr;
    }

    bool Tick(float DeltaTime)
    {
        (void)DeltaTime;

        TSharedPtr<FBridgeDisconnectedEvent> Disconnected;
        while (DisconnectQueue.Dequeue(Disconnected))
        {
            bConnected.store(false);
            ClearPendingCommands();
            CloseAllSessions();
            Owner->OnDisconnected.Broadcast(Disconnected->Reason);
        }

        TSharedPtr<FBridgeCommand> Command;
        while (CommandQueue.Dequeue(Command))
        {
            if (bConnected.load())
            {
                ExecuteCommand(*Command);
            }
        }

        return true;
    }

    void RunReader()
    {
        FString Error;
        if (!Pipe->Connect(Config.PipeName, Config.ConnectTimeoutMs, Error))
        {
            if (!Pipe->WasStopped())
            {
                ReportDisconnected(Error);
            }

            return;
        }

        if (!Handshake(Error))
        {
            if (!Pipe->WasStopped())
            {
                ReportDisconnected(Error);
            }

            return;
        }

        bConnected.store(true);
        WriterStartEvent->Trigger();

        while (bRunning.load() && !Pipe->WasStopped())
        {
            TArray<uint8> Payload;
            if (!Pipe->ReadFrame(InfiniteTimeoutMs, Payload, Error))
            {
                if (!Pipe->WasStopped())
                {
                    ReportDisconnected(Error);
                }

                return;
            }

            ProcessIncoming(Payload);
        }
    }

    void RunWriter()
    {
        while (bRunning.load() && !Pipe->WasStopped() && !WriterStartEvent->Wait(50))
        {
        }

        while (bRunning.load() && !Pipe->WasStopped())
        {
            TSharedPtr<TArray<uint8>> Payload;
            bool bWroteMessage = false;
            while (OutgoingQueue.Dequeue(Payload))
            {
                bWroteMessage = true;

                FString Error;
                if (!Pipe->WriteFrame(*Payload, InfiniteTimeoutMs, Error))
                {
                    if (!Pipe->WasStopped())
                    {
                        ReportDisconnected(Error);
                    }

                    return;
                }
            }

            if (!bWroteMessage)
            {
                OutgoingEvent->Wait(100);
            }
        }
    }

    bool Handshake(FString &OutError)
    {
        TSharedRef<FJsonObject> Request = MakeShared<FJsonObject>();
        Request->SetStringField(TEXT("jsonrpc"), TEXT("2.0"));
        Request->SetStringField(TEXT("id"), PluginHelloId);
        Request->SetStringField(TEXT("method"), TEXT("bridge.hello"));

        TSharedRef<FJsonObject> Params = MakeShared<FJsonObject>();
        Params->SetStringField(TEXT("token"), Config.Token);
        Params->SetNumberField(TEXT("protocolVersion"), FBridgeProtocol::Version);
        Params->SetStringField(TEXT("pluginVersion"), FBridgeProtocol::PluginVersion());
        Params->SetStringField(TEXT("role"), TEXT("unrealGame"));
        Request->SetObjectField(TEXT("params"), Params);

        TArray<uint8> RequestPayload;
        if (!FBridgeProtocol::EncodeJson(Request, RequestPayload, OutError) ||
            !Pipe->WriteFrame(RequestPayload, Config.ConnectTimeoutMs, OutError))
        {
            return false;
        }

        TArray<uint8> ResponsePayload;
        if (!Pipe->ReadFrame(Config.ConnectTimeoutMs, ResponsePayload, OutError))
        {
            return false;
        }

        TSharedPtr<FJsonObject> Response;
        if (!FBridgeProtocol::DecodeJson(ResponsePayload, Response, OutError))
        {
            return false;
        }

        const TSharedPtr<FJsonObject> *ErrorObject = nullptr;
        if (Response->TryGetObjectField(TEXT("error"), ErrorObject) && ErrorObject != nullptr && ErrorObject->IsValid())
        {
            FString Message;
            (*ErrorObject)->TryGetStringField(TEXT("message"), Message);
            OutError = Message.IsEmpty() ? TEXT("The Agent rejected the bridge handshake.") : Message;

            return false;
        }

        const TSharedPtr<FJsonObject> *ResultObject = nullptr;
        if (!Response->TryGetObjectField(TEXT("result"), ResultObject) || ResultObject == nullptr ||
            !ResultObject->IsValid())
        {
            OutError = TEXT("The Agent returned an invalid bridge handshake result.");

            return false;
        }

        bool bAccepted = false;
        if (!(*ResultObject)->TryGetBoolField(TEXT("accepted"), bAccepted) || !bAccepted)
        {
            OutError = TEXT("The Agent did not accept the bridge handshake.");

            return false;
        }

        FString ResponseId;
        if (Response->TryGetStringField(TEXT("id"), ResponseId) && ResponseId != PluginHelloId)
        {
            OutError = TEXT("The Agent returned a mismatched bridge handshake identifier.");

            return false;
        }

        return true;
    }

    void ProcessIncoming(const TArray<uint8> &Payload)
    {
        TSharedPtr<FJsonObject> Message;
        FString Error;
        if (!FBridgeProtocol::DecodeJson(Payload, Message, Error))
        {
            QueueRpc(FBridgeProtocol::BuildRpcError(nullptr, RpcParseError, Error));

            return;
        }

        TSharedPtr<FJsonValue> Id;
        if (const TSharedPtr<FJsonValue> *FoundId = Message->Values.Find(TEXT("id")))
        {
            Id = *FoundId;
        }

        FString JsonRpcVersion;
        if (!Message->TryGetStringField(TEXT("jsonrpc"), JsonRpcVersion) || JsonRpcVersion != TEXT("2.0"))
        {
            QueueRpc(FBridgeProtocol::BuildRpcError(Id, RpcInvalidRequest, TEXT("Only JSON-RPC 2.0 is supported.")));

            return;
        }

        FString Method;
        if (!Message->TryGetStringField(TEXT("method"), Method))
        {
            return;
        }

        if (!Id.IsValid())
        {
            QueueRpc(FBridgeProtocol::BuildRpcError(
                nullptr, RpcInvalidRequest, TEXT("Agent bridge calls must include a JSON-RPC id.")));

            return;
        }

        TSharedPtr<FJsonObject> Params;
        const TSharedPtr<FJsonObject> *FoundParams = nullptr;
        if (Message->TryGetObjectField(TEXT("params"), FoundParams) && FoundParams != nullptr && FoundParams->IsValid())
        {
            Params = *FoundParams;
        }

        HandleRequest(Id, Method, Params);
    }

    void HandleRequest(const TSharedPtr<FJsonValue> &Id, const FString &Method, const TSharedPtr<FJsonObject> &Params)
    {
        if (Method == TEXT("bridge.describe"))
        {
            QueueRpc(FBridgeProtocol::BuildRpcResponse(Id, FBridgeProtocol::BuildDescribeResult()));

            return;
        }

        if (Method == TEXT("session.open"))
        {
            HandleOpenSession(Id, Params);

            return;
        }

        if (Method == TEXT("session.signal"))
        {
            HandleSignalSession(Id, Params);

            return;
        }

        if (Method == TEXT("session.close"))
        {
            HandleCloseSession(Id, Params);

            return;
        }

        QueueRpc(FBridgeProtocol::BuildRpcError(
            Id, RpcMethodNotFound, FString::Printf(TEXT("Unknown Agent bridge method '%s'."), *Method)));
    }

    void HandleOpenSession(const TSharedPtr<FJsonValue> &Id, const TSharedPtr<FJsonObject> &Params)
    {
        FString SessionId;
        FString Error;
        if (!FBridgeProtocol::ParseSessionId(Params, SessionId, Error))
        {
            QueueRpc(FBridgeProtocol::BuildRpcError(Id, RpcInvalidParams, Error));

            return;
        }

        FNictusCoreRawSessionConfig SessionConfig;
        if (!FBridgeProtocol::ParseSessionConfig(Params, SessionConfig, Error))
        {
            QueueRpc(FBridgeProtocol::BuildRpcError(Id, RpcInvalidParams, Error));

            return;
        }

        if (SessionConfig.Session.Id != SessionId)
        {
            QueueRpc(FBridgeProtocol::BuildRpcError(
                Id, RpcInvalidParams, TEXT("Field 'params.session.id' must match 'params.sessionId'.")));

            return;
        }

        TSharedPtr<FBridgeCommand> Command = MakeShared<FBridgeCommand>();
        Command->Kind = EBridgeCommandKind::OpenSession;
        Command->ResponseId = Id;
        Command->SessionId = SessionId;
        Command->SessionConfig = MoveTemp(SessionConfig);
        CommandQueue.Enqueue(Command);
    }

    void HandleSignalSession(const TSharedPtr<FJsonValue> &Id, const TSharedPtr<FJsonObject> &Params)
    {
        FString SessionId;
        FString Error;
        FNictusCoreSignal Signal;
        if (!FBridgeProtocol::ParseSessionId(Params, SessionId, Error) ||
            !FBridgeProtocol::ParseSignal(Params, Signal, Error))
        {
            QueueRpc(FBridgeProtocol::BuildRpcError(Id, RpcInvalidParams, Error));

            return;
        }

        TSharedPtr<FBridgeCommand> Command = MakeShared<FBridgeCommand>();
        Command->Kind = EBridgeCommandKind::SignalSession;
        Command->ResponseId = Id;
        Command->SessionId = SessionId;
        Command->Signal = MoveTemp(Signal);
        CommandQueue.Enqueue(Command);
    }

    void HandleCloseSession(const TSharedPtr<FJsonValue> &Id, const TSharedPtr<FJsonObject> &Params)
    {
        FString SessionId;
        FString Error;
        if (!FBridgeProtocol::ParseSessionId(Params, SessionId, Error))
        {
            QueueRpc(FBridgeProtocol::BuildRpcError(Id, RpcInvalidParams, Error));

            return;
        }

        TSharedPtr<FBridgeCommand> Command = MakeShared<FBridgeCommand>();
        Command->Kind = EBridgeCommandKind::CloseSession;
        Command->ResponseId = Id;
        Command->SessionId = SessionId;
        CommandQueue.Enqueue(Command);
    }

    void ExecuteCommand(FBridgeCommand &Command)
    {
        switch (Command.Kind)
        {
        case EBridgeCommandKind::OpenSession:
            ExecuteOpenSession(Command);
            break;
        case EBridgeCommandKind::SignalSession:
            ExecuteSignalSession(Command);
            break;
        case EBridgeCommandKind::CloseSession:
            ExecuteCloseSession(Command);
            break;
        case EBridgeCommandKind::ReleaseClosedSession:
            CloseOwnedSession(Command.SessionId);
            break;
        }
    }

    void ExecuteOpenSession(FBridgeCommand &Command)
    {
        if (Sessions.Contains(Command.SessionId))
        {
            QueueRpc(FBridgeProtocol::BuildRpcError(
                Command.ResponseId,
                RpcApplicationError,
                FString::Printf(TEXT("Session '%s' is already open."), *Command.SessionId)));

            return;
        }

        TUniquePtr<FNictusCoreRawSession> Session = MakeUnique<FNictusCoreRawSession>();
        FString Error;
        if (!Session->Initialize(*Runtime, Command.SessionConfig, Error))
        {
            QueueRpc(FBridgeProtocol::BuildRpcError(Command.ResponseId, RpcApplicationError, Error));

            return;
        }

        const FString SessionId = Command.SessionId;
        Session->OnEvent.AddLambda(
            [this, SessionId](const FNictusCoreEvent &Event)
            {
                HandleCoreEvent(SessionId, Event);
            });

        FNictusCoreRawSession *SessionPointer = Session.Get();
        if (!SessionInitializer(SessionId, *SessionPointer, Error))
        {
            SessionPointer->Close();
            QueueRpc(FBridgeProtocol::BuildRpcError(Command.ResponseId, RpcApplicationError, Error));

            return;
        }

        Sessions.Add(SessionId, MoveTemp(Session));

        const auto Status = SessionPointer->Start();
        if (Status != NictusCoreStatusOk)
        {
            CloseOwnedSession(SessionId);
            QueueRpc(FBridgeProtocol::BuildRpcError(
                Command.ResponseId,
                RpcApplicationError,
                FString::Printf(TEXT("Failed to start Core session: status %d."), static_cast<int32>(Status))));

            return;
        }

        TSharedRef<FJsonObject> Result = MakeShared<FJsonObject>();
        Result->SetStringField(TEXT("sessionId"), SessionId);
        QueueRpc(FBridgeProtocol::BuildRpcResponse(Command.ResponseId, Result));
    }

    void ExecuteSignalSession(FBridgeCommand &Command)
    {
        const TUniquePtr<FNictusCoreRawSession> *Found = Sessions.Find(Command.SessionId);
        if (Found == nullptr || Found->Get() == nullptr)
        {
            QueueRpc(
                FBridgeProtocol::BuildRpcError(Command.ResponseId,
                                               RpcApplicationError,
                                               FString::Printf(TEXT("Session '%s' is not open."), *Command.SessionId)));

            return;
        }

        const auto Status = (*Found)->ReceiveSignal(Command.Signal);
        if (Status != NictusCoreStatusOk)
        {
            QueueRpc(FBridgeProtocol::BuildRpcError(
                Command.ResponseId,
                RpcApplicationError,
                FString::Printf(TEXT("Core rejected the signal: status %d."), static_cast<int32>(Status))));

            return;
        }

        TSharedRef<FJsonObject> Result = MakeShared<FJsonObject>();
        Result->SetStringField(TEXT("sessionId"), Command.SessionId);
        Result->SetBoolField(TEXT("accepted"), true);
        QueueRpc(FBridgeProtocol::BuildRpcResponse(Command.ResponseId, Result));
    }

    void ExecuteCloseSession(FBridgeCommand &Command)
    {
        CloseOwnedSession(Command.SessionId);

        TSharedRef<FJsonObject> Result = MakeShared<FJsonObject>();
        Result->SetStringField(TEXT("sessionId"), Command.SessionId);
        QueueRpc(FBridgeProtocol::BuildRpcResponse(Command.ResponseId, Result));
    }

    void HandleCoreEvent(const FString &SessionId, const FNictusCoreEvent &Event)
    {
        TSharedRef<FJsonObject> Params = MakeShared<FJsonObject>();
        Params->SetStringField(TEXT("sessionId"), SessionId);

        FString Method;
        switch (Event.Kind)
        {
        case NictusCoreEventReady:
            Method = TEXT("session.ready");
            break;
        case NictusCoreEventSignal:
            Method = TEXT("session.signal");
            Params = FBridgeProtocol::BuildSignalParams(SessionId, Event.Signal);
            break;
        case NictusCoreEventState:
            Method = TEXT("session.state");
            Params->SetStringField(TEXT("state"), FBridgeProtocol::SessionStateName(Event.SessionState));
            break;
        case NictusCoreEventError:
            Method = TEXT("session.error");
            Params->SetNumberField(TEXT("status"), static_cast<int32>(Event.Status));
            Params->SetStringField(TEXT("message"), Event.Message);
            break;
        case NictusCoreEventClosed:
            Method = TEXT("session.closed");
            Params->SetStringField(TEXT("message"), Event.Message);

            if (bRunning.load())
            {
                TSharedPtr<FBridgeCommand> Command = MakeShared<FBridgeCommand>();
                Command->Kind = EBridgeCommandKind::ReleaseClosedSession;
                Command->SessionId = SessionId;
                CommandQueue.Enqueue(Command);
            }
            break;
        default:
            return;
        }

        QueueRpc(FBridgeProtocol::BuildRpcNotification(Method, Params));
    }

    void QueueRpc(const TSharedRef<FJsonObject> &Object)
    {
        TArray<uint8> Payload;
        FString Error;
        if (FBridgeProtocol::EncodeJson(Object, Payload, Error))
        {
            QueueOutgoing(MoveTemp(Payload));
        }
    }

    void QueueOutgoing(TArray<uint8> &&Payload)
    {
        OutgoingQueue.Enqueue(MakeShared<TArray<uint8>>(MoveTemp(Payload)));
        if (OutgoingEvent != nullptr)
        {
            OutgoingEvent->Trigger();
        }
    }

    void ReportDisconnected(const FString &Reason)
    {
        bConnected.store(false);
        if (!bDisconnectReported.exchange(true))
        {
            TSharedPtr<FBridgeDisconnectedEvent> Event = MakeShared<FBridgeDisconnectedEvent>();
            Event->Reason = Reason.IsEmpty() ? TEXT("The Agent connection closed.") : Reason;
            DisconnectQueue.Enqueue(Event);
        }

        if (Pipe)
        {
            Pipe->RequestStop();
        }

        if (OutgoingEvent != nullptr)
        {
            OutgoingEvent->Trigger();
        }
    }

    void ClearPendingCommands()
    {
        TSharedPtr<FBridgeCommand> Command;
        while (CommandQueue.Dequeue(Command))
        {
        }
    }

    void CloseOwnedSession(const FString &SessionId)
    {
        TUniquePtr<FNictusCoreRawSession> Session;
        if (!Sessions.RemoveAndCopyValue(SessionId, Session))
        {
            return;
        }

        Owner->OnSessionClosed.Broadcast(SessionId, Session.Get());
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

    void ReturnEvents()
    {
        if (OutgoingEvent != nullptr)
        {
            FPlatformProcess::ReturnSynchEventToPool(OutgoingEvent);
            OutgoingEvent = nullptr;
        }

        if (WriterStartEvent != nullptr)
        {
            FPlatformProcess::ReturnSynchEventToPool(WriterStartEvent);
            WriterStartEvent = nullptr;
        }
    }

    FNictusAgentBridge *Owner = nullptr;
    FNictusCoreRuntime *Runtime = nullptr;
    FNictusAgentBridgeConfig Config;
    FNictusAgentSessionInitializer SessionInitializer;
    TUniquePtr<FNamedPipeClient> Pipe;
    TQueue<TSharedPtr<FBridgeCommand>, EQueueMode::Mpsc> CommandQueue;
    TQueue<TSharedPtr<FBridgeDisconnectedEvent>, EQueueMode::Mpsc> DisconnectQueue;
    TQueue<TSharedPtr<TArray<uint8>>, EQueueMode::Mpsc> OutgoingQueue;
    FEvent *OutgoingEvent = nullptr;
    FEvent *WriterStartEvent = nullptr;
    FTSTicker::FDelegateHandle TickerHandle;
    std::thread ReaderThread;
    std::thread WriterThread;
    TMap<FString, TUniquePtr<FNictusCoreRawSession>> Sessions;
    std::atomic_bool bRunning{false};
    std::atomic_bool bConnected{false};
    std::atomic_bool bDisconnectReported{false};
};

FNictusAgentBridge::FNictusAgentBridge() : Impl(MakeUnique<FImpl>(this))
{
}

FNictusAgentBridge::~FNictusAgentBridge() = default;

bool FNictusAgentBridge::LoadEnvironmentConfig(FNictusAgentBridgeConfig &OutConfig, FString &OutError)
{
    OutConfig.PipeName = FPlatformMisc::GetEnvironmentVariable(TEXT("NICTUS_BRIDGE_PIPE"));
    OutConfig.Token = FPlatformMisc::GetEnvironmentVariable(TEXT("NICTUS_BRIDGE_TOKEN"));
    OutConfig.PipeName.TrimStartAndEndInline();
    OutConfig.Token.TrimStartAndEndInline();

    if (OutConfig.PipeName.IsEmpty())
    {
        OutError = TEXT("NICTUS_BRIDGE_PIPE is not set.");

        return false;
    }

    if (OutConfig.Token.IsEmpty())
    {
        OutError = TEXT("NICTUS_BRIDGE_TOKEN is not set.");

        return false;
    }

    OutConfig.ConnectTimeoutMs = 10000u;

    return true;
}

bool FNictusAgentBridge::Start(FNictusCoreRuntime &Runtime,
                               const FNictusAgentBridgeConfig &Config,
                               FNictusAgentSessionInitializer Initializer,
                               FString &OutError)
{
    return Impl->Start(Runtime, Config, MoveTemp(Initializer), OutError);
}

bool FNictusAgentBridge::StartFromEnvironment(FNictusCoreRuntime &Runtime,
                                              FNictusAgentSessionInitializer Initializer,
                                              FString &OutError)
{
    FNictusAgentBridgeConfig Config;
    if (!LoadEnvironmentConfig(Config, OutError))
    {
        return false;
    }

    return Start(Runtime, Config, MoveTemp(Initializer), OutError);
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
