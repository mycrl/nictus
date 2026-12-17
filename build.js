import { existsSync } from "node:fs";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

import { AgentInstaller } from "./scripts/agent-installer.js";
import { BuildPaths } from "./scripts/build-paths.js";
import { parseCommandLine } from "./scripts/cli.js";
import { Distribution } from "./scripts/distribution/index.js";
import { FileSystem } from "./scripts/filesystem.js";
import { NativeDependencies } from "./scripts/native/index.js";
import { Toolchain } from "./scripts/toolchain.js";

/**
 * Orchestrates dependency setup, host builds, and distribution staging.
 */
class BuildApplication {
    constructor(root, selection) {
        this.command = selection.command;
        this.options = selection.options;
        this.paths = new BuildPaths(root);
        this.toolchain = new Toolchain(root);
        this.filesystem = new FileSystem(this.toolchain);
        this.native = new NativeDependencies(this.paths, this.toolchain, this.filesystem);
        this.profile = this.options.debug ? "Debug" : "Release";
        this.cargoProfile = this.options.debug ? "debug" : "release";
        this.distribution = new Distribution(
            this.paths,
            this.toolchain,
            this.filesystem,
            this.profile,
            this.cargoProfile,
        );
        this.agentInstaller = new AgentInstaller(
            this.paths,
            this.toolchain,
            this.filesystem,
            this.distribution,
            this.cargoProfile,
        );
    }

    async run() {
        if (this.command !== "gateway" && process.platform !== "win32") {
            throw new Error(
                "Full SDK, agent, and distribution builds require Windows. " +
                    "Run `node build.js gateway` on this host.",
            );
        }

        if (this.options.clean) {
            await this.cleanOutputs();
        }

        if (this.command === "setup") {
            await this.setup();
        } else if (this.command === "build") {
            await this.build();
        } else {
            await this.toolchain.phase("WebAssembly Gateway", () => this.buildGatewayWasm());
        }
    }

    async setup() {
        if (!this.options.skipInstall) {
            await this.toolchain.phase("JavaScript dependencies", () =>
                this.toolchain.runYarn(["install", "--frozen-lockfile"]),
            );
        }

        await this.toolchain.phase("Native streamer dependencies", () =>
            this.native.setupStreamer(),
        );

        await this.toolchain.phase("Native converter dependencies", () =>
            this.native.setupConvert(),
        );

        console.log("\nSetup complete.");
    }

    async build() {
        if (!this.options.skipInstall && !existsSync(path.join(this.paths.root, "node_modules"))) {
            await this.toolchain.phase("JavaScript dependencies", () =>
                this.toolchain.runYarn(["install", "--frozen-lockfile"]),
            );
        }

        if (!this.options.skipConsole) {
            await this.toolchain.phase("WebAssembly Gateway", () => this.buildGatewayWasm());
            await this.toolchain.phase("Console application", () =>
                this.toolchain.runYarn(["build:console"]),
            );
        }

        const buildHost = !this.options.skipNative && !this.options.skipRust;
        if (buildHost) {
            await this.native.assertPrepared();
        }

        if (!this.options.skipRust) {
            await this.toolchain.phase("Rust media and control services", () =>
                this.buildRust(buildHost),
            );

            if (buildHost) {
                await this.toolchain.phase("Single-file Agent installer", () =>
                    this.agentInstaller.build(),
                );
            }
        }

        await this.toolchain.phase("Stage distribution", () => this.distribution.stage(buildHost));
        console.log(`\nArtifacts: ${this.paths.distRoot}`);
    }

    buildGatewayWasm() {
        const wasmPack = this.toolchain.findExecutable("wasm-pack", ["--version"]);
        if (!wasmPack) {
            this.toolchain.run(this.toolchain.cargoExecutable(), [
                "install",
                "wasm-pack",
                "--locked",
            ]);
        }

        this.toolchain.runYarn(["workspace", "@nictus/gateway", "build"]);
    }

    buildRust(buildHost) {
        const packages = ["-p", "nictus-gateway", "-p", "nictus-broker", "-p", "nictus-core"];
        if (buildHost) {
            packages.push("-p", "nictus-agent");
        }

        this.toolchain.run(
            this.toolchain.cargoExecutable(),
            ["build", "--profile", this.cargoProfile, ...packages],
            { env: this.toolchain.rustEnvironment() },
        );
    }

    async cleanOutputs() {
        await this.filesystem.removeDirectory(this.paths.distRoot, this.paths.root);
        await this.filesystem.removeDirectory(
            this.paths.streamerBuildDir,
            this.paths.streamerCxxDir,
        );
    }
}

const root = path.dirname(fileURLToPath(import.meta.url));
await new BuildApplication(root, parseCommandLine(process.argv)).run();
