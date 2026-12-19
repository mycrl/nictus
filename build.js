import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

import { BuildPaths } from "./scripts/build-paths.js";
import { parseCommandLine } from "./scripts/cli.js";
import { Distribution } from "./scripts/distribution/index.js";
import { FileSystem } from "./scripts/filesystem.js";
import { NativeDependencies } from "./scripts/native/index.js";
import { Toolchain } from "./scripts/toolchain.js";

/**
 * Orchestrates dependency setup, Rust builds, and distribution staging.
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
            this.filesystem,
            this.profile,
            this.cargoProfile,
        );
    }

    async run() {
        if (process.platform !== "win32") {
            throw new Error("Nictus SDK, application, and distribution builds require Windows.");
        }

        if (this.options.clean) {
            await this.cleanOutputs();
        }

        if (this.command === "setup") {
            await this.setup();
        } else {
            await this.build();
        }
    }

    async setup() {
        await this.toolchain.phase("Native dependencies", () => this.native.setup());

        console.log("\nSetup complete.");
    }

    async build() {
        await this.toolchain.phase("Verify native dependencies", () => this.native.verify());
        await this.toolchain.phase("Rust workspace", () => this.buildRust());
        await this.toolchain.phase("Stage distribution", () => this.distribution.stage());

        console.log(`\nArtifacts: ${this.paths.distRoot}`);
    }

    buildRust() {
        this.toolchain.run(this.toolchain.cargoExecutable(), [
            "build",
            "--workspace",
            "--profile",
            this.cargoProfile,
        ]);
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
