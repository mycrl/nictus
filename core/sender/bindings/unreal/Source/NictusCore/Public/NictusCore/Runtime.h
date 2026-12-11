#pragma once

#include "CoreMinimal.h"
#include "NictusCore/RawCore.hpp"

/**
 * Unreal-facing owner for the process-level Nictus media runtime.
 *
 * Create one runtime after the engine graphics device and adapter are known,
 * then create one session per gateway session.
 */
class NICTUSCORE_API FNictusCoreRuntime final
{
  public:
    FNictusCoreRuntime() = default;
    ~FNictusCoreRuntime();

    FNictusCoreRuntime(const FNictusCoreRuntime &) = delete;
    FNictusCoreRuntime &operator=(const FNictusCoreRuntime &) = delete;

    /**
     * Creates the native SDK runtime on the default adapter.
     */
    bool Initialize(FString &OutError);

    /**
     * Creates the native SDK runtime on an explicit adapter LUID.
     */
    bool Initialize(uint32 AdapterLuidLow, int32 AdapterLuidHigh, FString &OutError);

    /**
     * Returns the raw native runtime.
     */
    nictus::core::Runtime *GetRawRuntime();

  private:
    TUniquePtr<nictus::core::Runtime> RawRuntime;
};
