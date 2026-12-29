#pragma once

#include "CoreMinimal.h"
#include "Dom/JsonObject.h"
#include "NictusCore/RawSession.h"

/**
 * Converts between the bridge protocol's Serde JSON representation and the
 * Core C ABI.
 *
 * Pipe transport, framing, and lifecycle stay in the nictus-agent-bridge
 * library. This class only maps the payload schema at the C ABI boundary.
 */
class FBridgeProtocol final
{
  public:
    static bool ParseSessionConfig(const FString &Json, FNictusCoreRawSessionConfig &OutConfig, FString &OutError);

    static bool ParseSignal(const FString &Json, FNictusCoreSignal &OutSignal, FString &OutError);

    static bool EncodeSignal(const FNictusCoreSignal &Signal, FString &OutJson, FString &OutError);

  private:
    static bool DecodeObject(const FString &Json, TSharedPtr<FJsonObject> &OutObject, FString &OutError);

    static bool EncodeObject(const TSharedRef<FJsonObject> &Object, FString &OutJson, FString &OutError);
};
