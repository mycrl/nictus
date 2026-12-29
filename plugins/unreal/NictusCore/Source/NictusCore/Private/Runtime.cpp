#include "NictusCore/Runtime.h"

#include <exception>

FNictusCoreRuntime::~FNictusCoreRuntime() = default;

bool FNictusCoreRuntime::Initialize(FString &OutError)
{
    if (RawRuntime)
    {
        OutError = TEXT("Nictus Core runtime is already initialized.");

        return false;
    }

    try
    {
        RawRuntime = MakeUnique<nictus::core::Runtime>();
    }
    catch (const std::exception &Exception)
    {
        OutError = TEXT("Failed to create Nictus Core runtime: ") + FString(UTF8_TO_TCHAR(Exception.what()));

        return false;
    }

    return true;
}

bool FNictusCoreRuntime::Initialize(uint32 AdapterLuidLow, int32 AdapterLuidHigh, FString &OutError)
{
    if (RawRuntime)
    {
        OutError = TEXT("Nictus Core runtime is already initialized.");

        return false;
    }

    NictusCoreOptions Options = nictus::core::default_options();
    Options.flags = NICTUS_CORE_OPTION_USE_ADAPTER_LUID;
    Options.adapter_luid_low = AdapterLuidLow;
    Options.adapter_luid_high = AdapterLuidHigh;

    try
    {
        RawRuntime = MakeUnique<nictus::core::Runtime>(&Options);
    }
    catch (const std::exception &Exception)
    {
        OutError = TEXT("Failed to create Nictus Core runtime: ") + FString(UTF8_TO_TCHAR(Exception.what()));

        return false;
    }

    return true;
}

nictus::core::Runtime *FNictusCoreRuntime::GetRawRuntime()
{
    return RawRuntime.Get();
}
