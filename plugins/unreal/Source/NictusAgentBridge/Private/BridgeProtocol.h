#pragma once

#include "CoreMinimal.h"
#include "Dom/JsonObject.h"
#include "NictusCore/RawSession.h"

/**
 * Pure JSON conversion helpers for the Agent bridge protocol.
 *
 * These helpers intentionally depend only on Unreal containers and FNictusCore
 * values. Gateway and protobuf types never enter the Unreal plugin.
 */
class FBridgeProtocol final
{
  public:
    static constexpr uint32 Version = 1u;

    static const TCHAR *PluginVersion();

    static bool EncodeJson(const TSharedRef<FJsonObject> &Object, TArray<uint8> &OutPayload, FString &OutError);

    static bool DecodeJson(const TArray<uint8> &Payload, TSharedPtr<FJsonObject> &OutObject, FString &OutError);

    static TSharedRef<FJsonObject> BuildDescribeResult();

    static TSharedRef<FJsonObject> BuildRpcResponse(const TSharedPtr<FJsonValue> &Id,
                                                    const TSharedRef<FJsonObject> &Result);

    static TSharedRef<FJsonObject> BuildRpcError(const TSharedPtr<FJsonValue> &Id, int32 Code, const FString &Message);

    static TSharedRef<FJsonObject> BuildRpcNotification(const FString &Method, const TSharedRef<FJsonObject> &Params);

    static bool ParseSessionId(const TSharedPtr<FJsonObject> &Params, FString &OutSessionId, FString &OutError);

    static bool ParseSessionConfig(const TSharedPtr<FJsonObject> &Params,
                                   FNictusCoreRawSessionConfig &OutConfig,
                                   FString &OutError);

    static TSharedRef<FJsonObject> BuildSignalParams(const FString &SessionId, const FNictusCoreSignal &Signal);

    static bool ParseSignal(const TSharedPtr<FJsonObject> &Params, FNictusCoreSignal &OutSignal, FString &OutError);

    static const TCHAR *SessionStateName(ENictusCoreSessionState State);
};
