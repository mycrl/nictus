#pragma once

#include "CoreMinimal.h"
#include "NictusCore/RawCore.hpp"

/**
 * Unreal-facing owner for the process-level Nictus sender runtime.
 *
 * Create one runtime on the graphics adapter used by the Unreal RHI, then
 * create one raw session per media connection. The runtime is independent from
 * Nictus Gateway and does not act as an Agent.
 */
class NICTUSCORE_API FNictusCoreRuntime final
{
  public:
    FNictusCoreRuntime() = default;
    ~FNictusCoreRuntime();

    FNictusCoreRuntime(const FNictusCoreRuntime &) = delete;
    FNictusCoreRuntime &operator=(const FNictusCoreRuntime &) = delete;

    /** Creates the native runtime with automatic adapter selection. */
    bool Initialize(FString &OutError);

    /** Creates the native runtime on an explicit DXGI adapter LUID. */
    bool Initialize(uint32 AdapterLuidLow, int32 AdapterLuidHigh, FString &OutError);

    /** Returns the raw runtime, or null before initialization. */
    nictus::core::Runtime *GetRawRuntime();

  private:
    TUniquePtr<nictus::core::Runtime> RawRuntime;
};
