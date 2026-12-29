#include "NictusCoreModule.h"

#include "HAL/PlatformProcess.h"
#include "Modules/ModuleManager.h"

#if WITH_EDITOR
#include "Interfaces/IPluginManager.h"
#include "Misc/Paths.h"
#endif

DEFINE_LOG_CATEGORY(LogNictusCore);

class FNictusCoreModule final : public IModuleInterface
{
  public:
    virtual void StartupModule() override
    {
#if WITH_EDITOR
        if (const TSharedPtr<IPlugin> Plugin = IPluginManager::Get().FindPlugin(TEXT("NictusCore")); Plugin.IsValid())
        {
            const FString RuntimeDirectory = FPaths::Combine(Plugin->GetBaseDir(), TEXT("Binaries"), TEXT("Win64"));
            const FString LibraryPath = FPaths::Combine(RuntimeDirectory, TEXT("nictus-core.dll"));

            FPlatformProcess::PushDllDirectory(*RuntimeDirectory);
            RuntimeLibrary = FPlatformProcess::GetDllHandle(*LibraryPath);
            FPlatformProcess::PopDllDirectory(*RuntimeDirectory);

            if (RuntimeLibrary == nullptr)
            {
                UE_LOG(LogNictusCore, Error, TEXT("Failed to load the Nictus Core runtime from '%s'."), *LibraryPath);
            }
        }
#endif
    }

    virtual void ShutdownModule() override
    {
        if (RuntimeLibrary != nullptr)
        {
            FPlatformProcess::FreeDllHandle(RuntimeLibrary);
            RuntimeLibrary = nullptr;
        }
    }

  private:
    void *RuntimeLibrary = nullptr;
};

IMPLEMENT_MODULE(FNictusCoreModule, NictusCore);
