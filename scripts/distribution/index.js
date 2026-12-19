import { existsSync } from "node:fs";
import { copyFile, mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import process from "node:process";

import { ThirdPartyLicenses } from "./licenses.js";

/**
 * Stages executables, runtimes, and licenses into the distribution directory.
 */
export class Distribution {
    constructor(paths, filesystem, profile, cargoProfile) {
        this.paths = paths;
        this.filesystem = filesystem;
        this.profile = profile;
        this.cargoProfile = cargoProfile;
        this.licenses = new ThirdPartyLicenses(paths);
    }

    async stage() {
        const agentOutput = path.join(this.paths.distRoot, "agent");
        const brokerOutput = path.join(this.paths.distRoot, "broker");
        const consoleOutput = path.join(this.paths.distRoot, "console");
        const libraryOutput = path.join(this.paths.distRoot, "lib");

        await this.filesystem.removeDirectory(this.paths.distRoot, this.paths.root);
        await Promise.all(
            [agentOutput, brokerOutput, consoleOutput, libraryOutput].map((directory) =>
                mkdir(directory, { recursive: true }),
            ),
        );

        const cargoOutput = this.paths.cargoOutput(this.cargoProfile);
        await copyFile(
            path.join(cargoOutput, "agent.exe"),
            path.join(agentOutput, "agent.exe"),
        );
        await copyFile(
            path.join(cargoOutput, "broker.exe"),
            path.join(brokerOutput, "broker.exe"),
        );
        await copyFile(
            path.join(this.paths.brokerDir, "Dockerfile"),
            path.join(brokerOutput, "Dockerfile"),
        );
        await copyFile(
            path.join(cargoOutput, "console.exe"),
            path.join(consoleOutput, "console.exe"),
        );

        const runtimeFiles = await this.collectRuntimeFiles([
            path.join(this.paths.ffmpegDir, "bin"),
            path.join(this.paths.rtxVideoSdkDir, "bin", "Windows", "x64", "rel"),
        ]);
        for (const [name, source] of runtimeFiles) {
            await copyFile(source, path.join(agentOutput, name));
            await copyFile(source, path.join(libraryOutput, name));
            await copyFile(source, path.join(consoleOutput, name));
        }

        await copyFile(
            path.join(this.paths.root, "LICENSE"),
            path.join(this.paths.distRoot, "LICENSE"),
        );
        const licenseOutput = await this.licenses.stage();

        const manifest = {
            builtAt: new Date().toISOString(),
            profile: this.profile,
            platform: process.platform,
            architecture: process.arch,
            agent: this.paths.relative(agentOutput),
            broker: this.paths.relative(brokerOutput),
            console: this.paths.relative(consoleOutput),
            libraries: this.paths.relative(libraryOutput),
            licenses: this.paths.relative(licenseOutput),
            runtimes: Array.from(runtimeFiles.keys()).sort(),
        };
        await writeFile(
            path.join(this.paths.distRoot, "manifest.json"),
            `${JSON.stringify(manifest, null, 4)}\n`,
        );
    }

    async collectRuntimeFiles(directories) {
        // Format, filter, device, shader, and CRT libraries are linked into the
        // host. Only DLLs needed by staged executables or the shared library
        // namespace are collected.
        const wanted = /^(rtc|av(?:codec|util)|sw(?:resample|scale)|nvngx_vsr).*\.dll$/i;
        const result = new Map();

        for (const directory of directories) {
            if (!existsSync(directory)) {
                continue;
            }

            for (const file of await this.filesystem.listFiles(directory)) {
                const name = path.basename(file);
                if (wanted.test(name)) {
                    result.set(name.toLowerCase(), file);
                }
            }
        }

        return new Map(Array.from(result, ([name, file]) => [path.basename(file), file]));
    }
}
