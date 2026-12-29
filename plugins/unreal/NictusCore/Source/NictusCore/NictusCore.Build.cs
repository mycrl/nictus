using System.IO;
using UnrealBuildTool;

/**
 * Links the Nictus Core native sender ABI and stages its runtime DLLs.
 */
public class NictusCore : ModuleRules
{
    public NictusCore(ReadOnlyTargetRules Target) : base(Target)
    {
        PCHUsage = PCHUsageMode.UseExplicitOrSharedPCHs;
        CppStandard = CppStandardVersion.Cpp20;
        bEnableExceptions = true;

        PublicDependencyModuleNames.AddRange(new[]
        {
            "ApplicationCore",
            "Core",
            "CoreUObject",
            "D3D12RHI",
            "Engine",
            "RHI",
            "RenderCore",
            "Slate",
            "SlateCore",
        });

        if (Target.bBuildEditor)
        {
            PrivateDependencyModuleNames.Add("Projects");
        }

        string ThirdPartyRoot = Path.Combine(PluginDirectory, "ThirdParty", "Nictus");
        string IncludePath = Path.Combine(ThirdPartyRoot, "Include");
        string LibraryPath = Path.Combine(ThirdPartyRoot, "Lib", "Win64", "nictus-core.lib");
        string RuntimeDirectory = Path.Combine(ThirdPartyRoot, "Bin", "Win64");

        PublicSystemIncludePaths.Add(IncludePath);
        PublicAdditionalLibraries.Add(LibraryPath);

        if (Target.bBuildEditor)
        {
            PublicDelayLoadDLLs.Add("nictus-core.dll");
        }

        PublicSystemLibraries.Add("d3d12.lib");

        if (!Directory.Exists(RuntimeDirectory))
        {
            throw new BuildException(
                "Nictus Core runtime directory is missing: " + RuntimeDirectory);
        }

        foreach (string RuntimeFile in Directory.GetFiles(RuntimeDirectory, "*.dll"))
        {
            RuntimeDependencies.Add(
                "$(BinaryOutputDir)/" + Path.GetFileName(RuntimeFile),
                RuntimeFile);
        }
    }
}
