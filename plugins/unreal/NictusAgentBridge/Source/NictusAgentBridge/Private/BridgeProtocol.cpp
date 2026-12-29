#include "BridgeProtocol.h"

#include <cmath>

#include "Dom/JsonValue.h"
#include "Serialization/JsonReader.h"
#include "Serialization/JsonSerializer.h"
#include "Serialization/JsonWriter.h"

namespace
{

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
    const FString Codec = Value.ToLower();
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
    const FString Type = Value.ToLower();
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

const TCHAR *DescriptionTypeName(ENictusCoreDescriptionType Type)
{
    switch (Type)
    {
    case ENictusCoreDescriptionType::Offer:
        return TEXT("offer");
    case ENictusCoreDescriptionType::PrAnswer:
        return TEXT("pranswer");
    case ENictusCoreDescriptionType::Answer:
        return TEXT("answer");
    case ENictusCoreDescriptionType::Rollback:
        return TEXT("rollback");
    default:
        return TEXT("offer");
    }
}

} // namespace

bool FBridgeProtocol::DecodeObject(const FString &Json, TSharedPtr<FJsonObject> &OutObject, FString &OutError)
{
    const TSharedRef<TJsonReader<>> Reader = TJsonReaderFactory<>::Create(Json);
    if (!FJsonSerializer::Deserialize(Reader, OutObject) || !OutObject.IsValid())
    {
        OutError = TEXT("The Agent bridge payload is not a JSON object.");

        return false;
    }

    return true;
}

bool FBridgeProtocol::EncodeObject(const TSharedRef<FJsonObject> &Object, FString &OutJson, FString &OutError)
{
    const TSharedRef<TJsonWriter<>> Writer = TJsonWriterFactory<>::Create(&OutJson);
    if (!FJsonSerializer::Serialize(Object, Writer))
    {
        OutError = TEXT("Failed to encode the Agent bridge signal.");

        return false;
    }

    return true;
}

bool FBridgeProtocol::ParseSessionConfig(const FString &Json, FNictusCoreRawSessionConfig &OutConfig, FString &OutError)
{
    TSharedPtr<FJsonObject> Root;
    if (!DecodeObject(Json, Root, OutError))
    {
        return false;
    }

    if (!Root->TryGetStringField(TEXT("id"), OutConfig.Session.Id) || OutConfig.Session.Id.IsEmpty())
    {
        OutError = TEXT("Field 'id' must be a non-empty string.");

        return false;
    }

    if (!Root->TryGetBoolField(TEXT("activeOffer"), OutConfig.bActiveOffer))
    {
        OutError = TEXT("Field 'activeOffer' must be a boolean.");

        return false;
    }

    if (!Root->TryGetBoolField(TEXT("audioEnabled"), OutConfig.bAudioEnabled))
    {
        OutError = TEXT("Field 'audioEnabled' must be a boolean.");

        return false;
    }

    TSharedPtr<FJsonObject> Video;
    if (!TryGetObject(Root, TEXT("video"), Video))
    {
        OutError = TEXT("Field 'video' must be an object.");

        return false;
    }

    FString Codec;
    if (!Video->TryGetStringField(TEXT("codec"), Codec) ||
        !ParseVideoCodec(Codec, OutConfig.Session.Video.Codec, OutError))
    {
        if (OutError.IsEmpty())
        {
            OutError = TEXT("Field 'video.codec' must be a string.");
        }

        return false;
    }

    TSharedPtr<FJsonObject> Resolution;
    if (!TryGetObject(Video, TEXT("resolution"), Resolution))
    {
        OutError = TEXT("Field 'video.resolution' must be an object.");

        return false;
    }

    if (!TryGetUInt32(Resolution, TEXT("width"), OutConfig.Session.Video.Width, OutError) ||
        !TryGetUInt32(Resolution, TEXT("height"), OutConfig.Session.Video.Height, OutError) ||
        !TryGetUInt32(Video, TEXT("fps"), OutConfig.Session.Video.Fps, OutError) ||
        !TryGetUInt32(Video, TEXT("minBitrateKbps"), OutConfig.Session.Video.MinBitrateKbps, OutError) ||
        !TryGetUInt32(Video, TEXT("bitrateKbps"), OutConfig.Session.Video.BitrateKbps, OutError) ||
        !TryGetUInt32(Video, TEXT("maxBitrateKbps"), OutConfig.Session.Video.MaxBitrateKbps, OutError))
    {
        OutError = FString::Printf(TEXT("session.video: %s"), *OutError);

        return false;
    }

    const TArray<TSharedPtr<FJsonValue>> *IceServers = nullptr;
    if (Root->TryGetArrayField(TEXT("iceServers"), IceServers) && IceServers != nullptr)
    {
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
            if (!ServerObject->TryGetArrayField(TEXT("urls"), Urls) || Urls == nullptr || Urls->IsEmpty())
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

            FString Username;
            if (ServerObject->TryGetStringField(TEXT("username"), Username))
            {
                Server.Username = Username;
            }

            FString Credential;
            if (ServerObject->TryGetStringField(TEXT("credential"), Credential))
            {
                Server.Credential = Credential;
            }

            OutConfig.Session.IceServers.Add(MoveTemp(Server));
        }
    }

    return true;
}

bool FBridgeProtocol::ParseSignal(const FString &Json, FNictusCoreSignal &OutSignal, FString &OutError)
{
    TSharedPtr<FJsonObject> Root;
    if (!DecodeObject(Json, Root, OutError))
    {
        return false;
    }

    TSharedPtr<FJsonObject> Body;
    if (TryGetObject(Root, TEXT("Offer"), Body))
    {
        OutSignal.Kind = ENictusCoreSignalKind::Offer;
    }
    else if (TryGetObject(Root, TEXT("Answer"), Body))
    {
        OutSignal.Kind = ENictusCoreSignalKind::Answer;
    }
    else if (TryGetObject(Root, TEXT("IceCandidate"), Body))
    {
        OutSignal.Kind = ENictusCoreSignalKind::IceCandidate;
    }
    else
    {
        OutError = TEXT("The signal must contain an Offer, Answer, or IceCandidate object.");

        return false;
    }

    if (OutSignal.Kind == ENictusCoreSignalKind::Offer || OutSignal.Kind == ENictusCoreSignalKind::Answer)
    {
        FString DescriptionType;
        if (!Body->TryGetStringField(TEXT("type"), DescriptionType) ||
            !ParseDescriptionType(DescriptionType, OutSignal.DescriptionType, OutError))
        {
            if (OutError.IsEmpty())
            {
                OutError = TEXT("Field 'type' must be a string.");
            }

            return false;
        }

        if (!Body->TryGetStringField(TEXT("sdp"), OutSignal.Sdp) || OutSignal.Sdp.IsEmpty())
        {
            OutError = TEXT("Field 'sdp' must be a non-empty string.");

            return false;
        }

        return true;
    }

    if (!Body->TryGetStringField(TEXT("candidate"), OutSignal.Candidate) || OutSignal.Candidate.IsEmpty())
    {
        OutError = TEXT("Field 'candidate' must be a non-empty string.");

        return false;
    }

    if (!Body->TryGetStringField(TEXT("sdp_mid"), OutSignal.SdpMid))
    {
        OutError = TEXT("Field 'sdp_mid' must be a string.");

        return false;
    }

    uint32 MlineIndex = 0;
    if (!TryGetUInt32(Body, TEXT("sdp_mline_index"), MlineIndex, OutError) || MlineIndex > 255u)
    {
        OutError = TEXT("Field 'sdp_mline_index' must be an integer from 0 to 255.");

        return false;
    }

    OutSignal.SdpMlineIndex = static_cast<uint8>(MlineIndex);

    return true;
}

bool FBridgeProtocol::EncodeSignal(const FNictusCoreSignal &Signal, FString &OutJson, FString &OutError)
{
    const TSharedRef<FJsonObject> Root = MakeShared<FJsonObject>();

    switch (Signal.Kind)
    {
    case ENictusCoreSignalKind::Offer: {
        const TSharedRef<FJsonObject> Description = MakeShared<FJsonObject>();
        Description->SetStringField(TEXT("type"), DescriptionTypeName(Signal.DescriptionType));
        Description->SetStringField(TEXT("sdp"), Signal.Sdp);
        Root->SetObjectField(TEXT("Offer"), Description);

        break;
    }
    case ENictusCoreSignalKind::Answer: {
        const TSharedRef<FJsonObject> Description = MakeShared<FJsonObject>();
        Description->SetStringField(TEXT("type"), DescriptionTypeName(Signal.DescriptionType));
        Description->SetStringField(TEXT("sdp"), Signal.Sdp);
        Root->SetObjectField(TEXT("Answer"), Description);

        break;
    }
    case ENictusCoreSignalKind::IceCandidate: {
        const TSharedRef<FJsonObject> Candidate = MakeShared<FJsonObject>();
        Candidate->SetStringField(TEXT("candidate"), Signal.Candidate);
        Candidate->SetStringField(TEXT("sdp_mid"), Signal.SdpMid);
        Candidate->SetNumberField(TEXT("sdp_mline_index"), Signal.SdpMlineIndex);
        Root->SetObjectField(TEXT("IceCandidate"), Candidate);

        break;
    }
    default:
        OutError = TEXT("The Core event contains an unsupported signal kind.");

        return false;
    }

    return EncodeObject(Root, OutJson, OutError);
}
