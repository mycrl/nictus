#include "HAL/PlatformProcess.h"
#include "Modules/ModuleManager.h"

#if WITH_EDITOR
#include "Interfaces/IPluginManager.h"
#include "Misc/Paths.h"
#endif

DEFINE_LOG_CATEGORY_STATIC(LogNictusAgentBridge, Log, All);

class FNictusAgentBridgeModule final : public IModuleInterface
{
  public:
    virtual void StartupModule() override
    {
#if WITH_EDITOR
        if (const TSharedPtr<IPlugin> Plugin = IPluginManager::Get().FindPlugin(TEXT("NictusAgentBridge"));
            Plugin.IsValid())
        {
            const FString RuntimeDirectory = FPaths::Combine(Plugin->GetBaseDir(), TEXT("Binaries"), TEXT("Win64"));
            const FString LibraryPath = FPaths::Combine(RuntimeDirectory, TEXT("nictus_agent_bridge.dll"));

            FPlatformProcess::PushDllDirectory(*RuntimeDirectory);
            RuntimeLibrary = FPlatformProcess::GetDllHandle(*LibraryPath);
            FPlatformProcess::PopDllDirectory(*RuntimeDirectory);

            if (RuntimeLibrary == nullptr)
            {
                UE_LOG(LogNictusAgentBridge,
                       Error,
                       TEXT("Failed to load the Nictus Agent Bridge runtime from '%s'."),
                       *LibraryPath);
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

IMPLEMENT_MODULE(FNictusAgentBridgeModule, NictusAgentBridge);
