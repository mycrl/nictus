using UnrealBuildTool;

/**
 * Runs the local Agent control channel and maps session commands to NictusCore.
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
    }
}
