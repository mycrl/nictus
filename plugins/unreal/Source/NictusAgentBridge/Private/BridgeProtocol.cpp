#include "BridgeProtocol.h"

#include <cmath>

#include "Dom/JsonValue.h"
#include "Serialization/JsonReader.h"
#include "Serialization/JsonSerializer.h"
#include "Serialization/JsonWriter.h"

namespace
{

FString Lower(const FString &Value)
{
    return Value.ToLower();
}

bool TryGetObject(const TSharedPtr<FJsonObject> &Object, const TCHAR *Field, TSharedPtr<FJsonObject> &OutObject)
{
    const TSharedPtr<FJsonObject> *Found = nullptr;
    if (!Object.IsValid() || !Object->TryGetObjectField(Field, Found) || Found == nullptr || !Found->IsValid())
    {
        return false;
    }

    OutObject = *Found;

    return true;
}

bool TryGetArray(const TSharedPtr<FJsonObject> &Object,
                 const TCHAR *Field,
                 const TArray<TSharedPtr<FJsonValue>> *&OutArray)
{
    if (!Object.IsValid() || !Object->TryGetArrayField(Field, OutArray) || OutArray == nullptr)
    {
        return false;
    }

    return true;
}

bool TryGetUInt32(const TSharedPtr<FJsonObject> &Object, const TCHAR *Field, uint32 &OutValue, FString &OutError)
{
    double Number = 0.0;
    if (!Object->TryGetNumberField(Field, Number) || !std::isfinite(Number) || Number < 0.0 ||
        Number > static_cast<double>(0xffffffffu) || std::floor(Number) != Number)
    {
        OutError = FString::Printf(TEXT("Field '%s' must be an unsigned 32-bit integer."), Field);

        return false;
    }

    OutValue = static_cast<uint32>(Number);

    return true;
}

bool ParseVideoCodec(const FString &Value, ENictusCoreVideoCodec &OutCodec, FString &OutError)
{
    const FString Codec = Lower(Value);
    if (Codec == TEXT("av1"))
    {
        OutCodec = ENictusCoreVideoCodec::AV1;

        return true;
    }

    if (Codec == TEXT("avc"))
    {
        OutCodec = ENictusCoreVideoCodec::AVC;

        return true;
    }

    if (Codec == TEXT("hevc"))
    {
        OutCodec = ENictusCoreVideoCodec::HEVC;

        return true;
    }

    OutError = FString::Printf(TEXT("Unsupported video codec '%s'."), *Value);

    return false;
}

bool ParseDescriptionType(const FString &Value, ENictusCoreDescriptionType &OutType, FString &OutError)
{
    const FString Type = Lower(Value);
    if (Type == TEXT("offer"))
    {
        OutType = ENictusCoreDescriptionType::Offer;

        return true;
    }

    if (Type == TEXT("pranswer"))
    {
        OutType = ENictusCoreDescriptionType::PrAnswer;

        return true;
    }

    if (Type == TEXT("answer"))
    {
        OutType = ENictusCoreDescriptionType::Answer;

        return true;
    }

    if (Type == TEXT("rollback"))
    {
        OutType = ENictusCoreDescriptionType::Rollback;

        return true;
    }

    OutError = FString::Printf(TEXT("Unsupported SDP description type '%s'."), *Value);

    return false;
}

TSharedRef<FJsonObject> BuildSignalObject(const FNictusCoreSignal &Signal)
{
    TSharedRef<FJsonObject> Object = MakeShared<FJsonObject>();
    const auto DescriptionTypeName = [](ENictusCoreDescriptionType Type)
    {
        switch (Type)
        {
        case ENictusCoreDescriptionType::Offer:
            return TEXT("offer");
        case ENictusCoreDescriptionType::PrAnswer:
            return TEXT("prAnswer");
        case ENictusCoreDescriptionType::Answer:
            return TEXT("answer");
        case ENictusCoreDescriptionType::Rollback:
            return TEXT("rollback");
        default:
            return TEXT("offer");
        }
    };

    switch (Signal.Kind)
    {
    case ENictusCoreSignalKind::Offer:
        Object->SetStringField(TEXT("kind"), TEXT("offer"));
        Object->SetStringField(TEXT("descriptionType"), DescriptionTypeName(Signal.DescriptionType));
        Object->SetStringField(TEXT("sdp"), Signal.Sdp);
        break;
    case ENictusCoreSignalKind::Answer:
        Object->SetStringField(TEXT("kind"), TEXT("answer"));
        Object->SetStringField(TEXT("descriptionType"), DescriptionTypeName(Signal.DescriptionType));
        Object->SetStringField(TEXT("sdp"), Signal.Sdp);
        break;
    case ENictusCoreSignalKind::IceCandidate:
        Object->SetStringField(TEXT("kind"), TEXT("iceCandidate"));
        Object->SetStringField(TEXT("candidate"), Signal.Candidate);
        Object->SetStringField(TEXT("sdpMid"), Signal.SdpMid);
        Object->SetNumberField(TEXT("sdpMlineIndex"), Signal.SdpMlineIndex);
        break;
    default:
        break;
    }

    return Object;
}

} // namespace

bool FBridgeProtocol::EncodeJson(const TSharedRef<FJsonObject> &Object, TArray<uint8> &OutPayload, FString &OutError)
{
    FString Text;
    const TSharedRef<TJsonWriter<>> Writer = TJsonWriterFactory<>::Create(&Text);
    if (!FJsonSerializer::Serialize(Object, Writer))
    {
        OutError = TEXT("Failed to serialize the Agent bridge JSON message.");

        return false;
    }

    FTCHARToUTF8 Converter(*Text);
    OutPayload.SetNumUninitialized(Converter.Length());
    if (Converter.Length() > 0)
    {
        FMemory::Memcpy(OutPayload.GetData(), Converter.Get(), static_cast<SIZE_T>(Converter.Length()));
    }

    return true;
}

bool FBridgeProtocol::DecodeJson(const TArray<uint8> &Payload, TSharedPtr<FJsonObject> &OutObject, FString &OutError)
{
    if (Payload.Num() == 0)
    {
        OutError = TEXT("The Agent bridge received an empty JSON message.");

        return false;
    }

    FUTF8ToTCHAR Converter(reinterpret_cast<const ANSICHAR *>(Payload.GetData()), Payload.Num());
    FString Text;
    Text.AppendChars(Converter.Get(), Converter.Length());

    const TSharedRef<TJsonReader<>> Reader = TJsonReaderFactory<>::Create(Text);
    if (!FJsonSerializer::Deserialize(Reader, OutObject) || !OutObject.IsValid())
    {
        OutError = TEXT("The Agent bridge received invalid JSON.");

        return false;
    }

    return true;
}

const TCHAR *FBridgeProtocol::PluginVersion()
{
    return TEXT("0.3.0");
}

TSharedRef<FJsonObject> FBridgeProtocol::BuildDescribeResult()
{
    TSharedRef<FJsonObject> Result = MakeShared<FJsonObject>();
    Result->SetStringField(TEXT("role"), TEXT("unrealGame"));
    Result->SetStringField(TEXT("pluginVersion"), PluginVersion());
    Result->SetNumberField(TEXT("protocolVersion"), Version);

    TSharedRef<FJsonObject> Capabilities = MakeShared<FJsonObject>();
    Capabilities->SetBoolField(TEXT("sender"), true);
    Capabilities->SetBoolField(TEXT("audio"), true);
    Capabilities->SetBoolField(TEXT("sharedTexture"), true);
    Capabilities->SetStringField(TEXT("sharedTextureApi"), TEXT("d3d12"));

    TArray<TSharedPtr<FJsonValue>> Codecs;
    Codecs.Add(MakeShared<FJsonValueString>(TEXT("av1")));
    Codecs.Add(MakeShared<FJsonValueString>(TEXT("avc")));
    Codecs.Add(MakeShared<FJsonValueString>(TEXT("hevc")));
    Capabilities->SetArrayField(TEXT("videoCodecs"), Codecs);
    Result->SetObjectField(TEXT("capabilities"), Capabilities);

    return Result;
}

TSharedRef<FJsonObject> FBridgeProtocol::BuildRpcResponse(const TSharedPtr<FJsonValue> &Id,
                                                          const TSharedRef<FJsonObject> &Result)
{
    TSharedRef<FJsonObject> Response = MakeShared<FJsonObject>();
    Response->SetStringField(TEXT("jsonrpc"), TEXT("2.0"));
    TSharedPtr<FJsonValue> ResponseId = Id;
    if (!ResponseId.IsValid())
    {
        ResponseId = MakeShared<FJsonValueNull>();
    }

    Response->SetField(TEXT("id"), ResponseId);
    Response->SetObjectField(TEXT("result"), Result);

    return Response;
}

TSharedRef<FJsonObject> FBridgeProtocol::BuildRpcError(const TSharedPtr<FJsonValue> &Id,
                                                       int32 Code,
                                                       const FString &Message)
{
    TSharedRef<FJsonObject> Response = MakeShared<FJsonObject>();
    Response->SetStringField(TEXT("jsonrpc"), TEXT("2.0"));
    TSharedPtr<FJsonValue> ResponseId = Id;
    if (!ResponseId.IsValid())
    {
        ResponseId = MakeShared<FJsonValueNull>();
    }

    Response->SetField(TEXT("id"), ResponseId);

    TSharedRef<FJsonObject> Error = MakeShared<FJsonObject>();
    Error->SetNumberField(TEXT("code"), Code);
    Error->SetStringField(TEXT("message"), Message);
    Response->SetObjectField(TEXT("error"), Error);

    return Response;
}

TSharedRef<FJsonObject> FBridgeProtocol::BuildRpcNotification(const FString &Method,
                                                              const TSharedRef<FJsonObject> &Params)
{
    TSharedRef<FJsonObject> Notification = MakeShared<FJsonObject>();
    Notification->SetStringField(TEXT("jsonrpc"), TEXT("2.0"));
    Notification->SetStringField(TEXT("method"), Method);
    Notification->SetObjectField(TEXT("params"), Params);

    return Notification;
}

bool FBridgeProtocol::ParseSessionId(const TSharedPtr<FJsonObject> &Params, FString &OutSessionId, FString &OutError)
{
    if (!Params.IsValid() || !Params->TryGetStringField(TEXT("sessionId"), OutSessionId) || OutSessionId.IsEmpty())
    {
        OutError = TEXT("Field 'params.sessionId' must be a non-empty string.");

        return false;
    }

    return true;
}

bool FBridgeProtocol::ParseSessionConfig(const TSharedPtr<FJsonObject> &Params,
                                         FNictusCoreRawSessionConfig &OutConfig,
                                         FString &OutError)
{
    TSharedPtr<FJsonObject> Session;
    if (!TryGetObject(Params, TEXT("session"), Session))
    {
        OutError = TEXT("Field 'params.session' must be an object.");

        return false;
    }

    if (!Session->TryGetStringField(TEXT("id"), OutConfig.Session.Id) || OutConfig.Session.Id.IsEmpty())
    {
        OutError = TEXT("Field 'params.session.id' must be a non-empty string.");

        return false;
    }

    TSharedPtr<FJsonObject> Video;
    if (!TryGetObject(Session, TEXT("video"), Video))
    {
        OutError = TEXT("Field 'params.session.video' must be an object.");

        return false;
    }

    FString Codec;
    if (!Video->TryGetStringField(TEXT("codec"), Codec) ||
        !ParseVideoCodec(Codec, OutConfig.Session.Video.Codec, OutError))
    {
        if (OutError.IsEmpty())
        {
            OutError = TEXT("Field 'params.session.video.codec' must be a string.");
        }

        return false;
    }

    if (!TryGetUInt32(Video, TEXT("width"), OutConfig.Session.Video.Width, OutError) ||
        !TryGetUInt32(Video, TEXT("height"), OutConfig.Session.Video.Height, OutError) ||
        !TryGetUInt32(Video, TEXT("fps"), OutConfig.Session.Video.Fps, OutError) ||
        !TryGetUInt32(Video, TEXT("bitrateKbps"), OutConfig.Session.Video.BitrateKbps, OutError))
    {
        OutError = FString::Printf(TEXT("params.session.video: %s"), *OutError);

        return false;
    }

    if (Session->HasField(TEXT("iceServers")))
    {
        const TArray<TSharedPtr<FJsonValue>> *IceServers = nullptr;
        if (!TryGetArray(Session, TEXT("iceServers"), IceServers))
        {
            OutError = TEXT("Field 'params.session.iceServers' must be an array.");

            return false;
        }

        for (int32 Index = 0; Index < IceServers->Num(); ++Index)
        {
            const TSharedPtr<FJsonObject> ServerObject =
                (*IceServers)[Index].IsValid() ? (*IceServers)[Index]->AsObject() : nullptr;
            if (!ServerObject.IsValid())
            {
                OutError = FString::Printf(TEXT("ICE server %d must be an object."), Index);

                return false;
            }

            const TArray<TSharedPtr<FJsonValue>> *Urls = nullptr;
            if (!TryGetArray(ServerObject, TEXT("urls"), Urls) || Urls->IsEmpty())
            {
                OutError = FString::Printf(TEXT("ICE server %d must contain a non-empty 'urls' array."), Index);

                return false;
            }

            FNictusCoreIceServer Server;
            for (const TSharedPtr<FJsonValue> &Value : *Urls)
            {
                FString Url;
                if (!Value.IsValid() || !Value->TryGetString(Url) || Url.IsEmpty())
                {
                    OutError = FString::Printf(TEXT("ICE server %d contains an invalid URL."), Index);

                    return false;
                }

                Server.Urls.Add(MoveTemp(Url));
            }

            FString Text;
            if (ServerObject->TryGetStringField(TEXT("username"), Text))
            {
                Server.Username = Text;
            }

            if (ServerObject->TryGetStringField(TEXT("credential"), Text))
            {
                Server.Credential = Text;
            }

            OutConfig.Session.IceServers.Add(MoveTemp(Server));
        }
    }

    if (Params->HasField(TEXT("audioEnabled")) &&
        !Params->TryGetBoolField(TEXT("audioEnabled"), OutConfig.bAudioEnabled))
    {
        OutError = TEXT("Field 'params.audioEnabled' must be a boolean.");

        return false;
    }

    return true;
}

TSharedRef<FJsonObject> FBridgeProtocol::BuildSignalParams(const FString &SessionId, const FNictusCoreSignal &Signal)
{
    TSharedRef<FJsonObject> Params = MakeShared<FJsonObject>();
    Params->SetStringField(TEXT("sessionId"), SessionId);
    Params->SetObjectField(TEXT("signal"), BuildSignalObject(Signal));

    return Params;
}

bool FBridgeProtocol::ParseSignal(const TSharedPtr<FJsonObject> &Params,
                                  FNictusCoreSignal &OutSignal,
                                  FString &OutError)
{
    TSharedPtr<FJsonObject> Signal;
    if (!TryGetObject(Params, TEXT("signal"), Signal))
    {
        OutError = TEXT("Field 'params.signal' must be an object.");

        return false;
    }

    FString Kind;
    if (!Signal->TryGetStringField(TEXT("kind"), Kind))
    {
        OutError = TEXT("Field 'params.signal.kind' must be a string.");

        return false;
    }

    const FString NormalizedKind = Lower(Kind);
    if (NormalizedKind == TEXT("offer") || NormalizedKind == TEXT("answer"))
    {
        OutSignal.Kind = NormalizedKind == TEXT("offer") ? ENictusCoreSignalKind::Offer : ENictusCoreSignalKind::Answer;

        FString DescriptionType;
        if (!Signal->TryGetStringField(TEXT("descriptionType"), DescriptionType) ||
            !ParseDescriptionType(DescriptionType, OutSignal.DescriptionType, OutError))
        {
            if (OutError.IsEmpty())
            {
                OutError = TEXT("Field 'params.signal.descriptionType' must be a string.");
            }

            return false;
        }

        if (!Signal->TryGetStringField(TEXT("sdp"), OutSignal.Sdp) || OutSignal.Sdp.IsEmpty())
        {
            OutError = TEXT("Field 'params.signal.sdp' must be a non-empty string.");

            return false;
        }

        return true;
    }

    if (NormalizedKind == TEXT("icecandidate"))
    {
        OutSignal.Kind = ENictusCoreSignalKind::IceCandidate;
        if (!Signal->TryGetStringField(TEXT("candidate"), OutSignal.Candidate) || OutSignal.Candidate.IsEmpty())
        {
            OutError = TEXT("Field 'params.signal.candidate' must be a non-empty string.");

            return false;
        }

        if (!Signal->TryGetStringField(TEXT("sdpMid"), OutSignal.SdpMid))
        {
            OutError = TEXT("Field 'params.signal.sdpMid' must be a string.");

            return false;
        }

        uint32 MlineIndex = 0;
        if (!TryGetUInt32(Signal, TEXT("sdpMlineIndex"), MlineIndex, OutError) || MlineIndex > 255u)
        {
            OutError = TEXT("Field 'params.signal.sdpMlineIndex' must be an integer from 0 to 255.");

            return false;
        }

        OutSignal.SdpMlineIndex = static_cast<uint8>(MlineIndex);

        return true;
    }

    OutError = FString::Printf(TEXT("Unsupported signal kind '%s'."), *Kind);

    return false;
}

const TCHAR *FBridgeProtocol::SessionStateName(ENictusCoreSessionState State)
{
    switch (State)
    {
    case ENictusCoreSessionState::New:
        return TEXT("new");
    case ENictusCoreSessionState::Connecting:
        return TEXT("connecting");
    case ENictusCoreSessionState::Connected:
        return TEXT("connected");
    case ENictusCoreSessionState::Disconnected:
        return TEXT("disconnected");
    case ENictusCoreSessionState::Failed:
        return TEXT("failed");
    case ENictusCoreSessionState::Closed:
        return TEXT("closed");
    default:
        return TEXT("unknown");
    }
}
