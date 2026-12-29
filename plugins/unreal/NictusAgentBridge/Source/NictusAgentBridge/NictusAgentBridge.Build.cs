using System.IO;
using UnrealBuildTool;

/**
 * Adapts the nictus-agent-bridge C ABI to game-owned NictusCore sessions.
 */
public class NictusAgentBridge : ModuleRules
{
    public NictusAgentBridge(ReadOnlyTargetRules Target) : base(Target)
    {
        PCHUsage = PCHUsageMode.UseExplicitOrSharedPCHs;
        CppStandard = CppStandardVersion.Cpp20;
        bEnableExceptions = true;

        PublicDependencyModuleNames.AddRange(new[]
        {
            "Core",
            "CoreUObject",
            "Engine",
            "NictusCore",
        });

        PrivateDependencyModuleNames.AddRange(new[]
        {
            "Json",
        });

        if (Target.bBuildEditor)
        {
            PrivateDependencyModuleNames.Add("Projects");
        }

        string ThirdPartyRoot = Path.Combine(PluginDirectory, "ThirdParty", "AgentBridge");
        string IncludePath = Path.Combine(ThirdPartyRoot, "Include");
        string LibraryPath = Path.Combine(ThirdPartyRoot, "Lib", "Win64", "nictus-agent-bridge.lib");
        string RuntimeDirectory = Path.Combine(ThirdPartyRoot, "Bin", "Win64");

        PublicSystemIncludePaths.Add(IncludePath);
        PublicAdditionalLibraries.Add(LibraryPath);

        if (Target.bBuildEditor)
        {
            PublicDelayLoadDLLs.Add("nictus_agent_bridge.dll");
        }

        if (!Directory.Exists(RuntimeDirectory))
        {
            throw new BuildException(
                "Nictus Agent bridge runtime directory is missing: " + RuntimeDirectory);
        }

        foreach (string RuntimeFile in Directory.GetFiles(RuntimeDirectory, "*.dll"))
        {
            RuntimeDependencies.Add(
                "$(BinaryOutputDir)/" + Path.GetFileName(RuntimeFile),
                RuntimeFile);
        }
    }
}
