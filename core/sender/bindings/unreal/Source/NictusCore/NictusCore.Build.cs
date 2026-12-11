using System.IO;
using UnrealBuildTool;

/**
 * Adds the Nictus Core C ABI, D3D12 shared ring, and Win64 native runtimes.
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
            "Core",
            "CoreUObject",
            "Engine",
            "RHI",
        });

        string ThirdPartyRoot = Path.Combine(PluginDirectory, "ThirdParty", "Nictus");
        string IncludePath = Path.Combine(ThirdPartyRoot, "Include");
        string LibraryPath = Path.Combine(ThirdPartyRoot, "Lib", "Win64", "nictus-core.lib");
        string RuntimeDirectory = Path.Combine(ThirdPartyRoot, "Bin", "Win64");

        PublicSystemIncludePaths.Add(IncludePath);
        PublicAdditionalLibraries.Add(LibraryPath);
        PublicSystemLibraries.Add("d3d12.lib");

        string[] RuntimeFiles =
        {
            "nictus-core.dll",
            "avcodec-62.dll",
            "avutil-60.dll",
            "swresample-6.dll",
            "swscale-9.dll",
        };

        foreach (string Name in RuntimeFiles)
        {
            RuntimeDependencies.Add(
                "$(PluginDir)/ThirdParty/Nictus/Bin/Win64/" + Name,
                Path.Combine(RuntimeDirectory, Name));
        }
    }
}
