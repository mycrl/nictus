import { Argument, Command } from "commander";

/**
 * Parses the build entry-point command line.
 *
 * Commander owns help output, argument choices, unknown-option errors, and exit
 * codes so the build orchestration does not need to inspect raw arguments.
 */
export function parseCommandLine(argv) {
    const cli = new Command()
        .name("build.js")
        .description(
            "Build Nictus native applications and prepare Windows SDK distribution artifacts",
        )
        .usage("[command] [options]")
        .addArgument(
            new Argument("[command]", "operation to run")
                .choices(["setup", "build"])
                .default("build"),
        )
        .option("--debug", "build Rust artifacts with the Debug profile")
        .option("--clean", "remove generated distribution and native build output first")
        .showSuggestionAfterError()
        .addHelpText(
            "after",
            `
Examples:
  node build.js
  node build.js build --debug
  node build.js setup
`,
        )
        .parse(argv);

    return {
        command: cli.processedArgs[0] ?? "build",
        options: {
            clean: cli.opts().clean,
            debug: cli.opts().debug,
        },
    };
}
