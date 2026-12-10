using System.IO;
using UnrealBuildTool;

/**
 * Adds the Nictus C ABI and Win64 import library to the Unreal module.
 */
public class NictusGateway : ModuleRules
{
    public NictusGateway(ReadOnlyTargetRules Target) : base(Target)
    {
        PCHUsage = PCHUsageMode.UseExplicitOrSharedPCHs;
        CppStandard = CppStandardVersion.Cpp20;
        bEnableExceptions = true;

        PublicDependencyModuleNames.AddRange(new[]
        {
            "Core",
            "CoreUObject",
            "Engine",
        });

        string ThirdPartyRoot = Path.Combine(PluginDirectory, "ThirdParty", "Nictus");
        string IncludePath = Path.Combine(ThirdPartyRoot, "Include");
        string LibraryPath = Path.Combine(ThirdPartyRoot, "Lib", "Win64", "nictus-gateway.lib");
        string RuntimePath = Path.Combine(ThirdPartyRoot, "Bin", "Win64", "nictus-gateway.dll");

        PublicSystemIncludePaths.Add(IncludePath);
        PublicAdditionalLibraries.Add(LibraryPath);
        RuntimeDependencies.Add("$(PluginDir)/ThirdParty/Nictus/Bin/Win64/nictus-gateway.dll", RuntimePath);
    }
}
