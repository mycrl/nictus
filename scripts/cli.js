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
            "Build the gateway everywhere and prepare Windows SDK distribution artifacts",
        )
        .usage("[command] [options]")
        .addArgument(
            new Argument("[command]", "operation to run")
                .choices(["setup", "build", "gateway"])
                .default("build"),
        )
        .option("--debug", "build Rust artifacts with the Debug profile")
        .option("--skip-install", "reuse the installed JavaScript dependencies")
        .option("--skip-console", "reuse the existing WebAssembly and console build")
        .option("--skip-native", "skip native host dependencies and artifacts")
        .option("--skip-rust", "skip all Rust host builds")
        .option("--clean", "remove generated distribution and native build output first")
        .showSuggestionAfterError()
        .addHelpText(
            "after",
            `
Examples:
  node build.js
  node build.js build --debug
  node build.js setup --skip-install
  node build.js gateway
  bash -lc "yarn install --frozen-lockfile && node build.js gateway"
`,
        )
        .parse(argv);

    return {
        command: cli.processedArgs[0] ?? "build",
        options: {
            clean: cli.opts().clean,
            debug: cli.opts().debug,
            skipConsole: cli.opts().skipConsole,
            skipInstall: cli.opts().skipInstall,
            skipNative: cli.opts().skipNative,
            skipRust: cli.opts().skipRust,
        },
    };
}
