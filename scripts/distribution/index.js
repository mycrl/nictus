import { existsSync } from "node:fs";
import { copyFile, cp, mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import process from "node:process";

import { ThirdPartyLicenses } from "./licenses.js";
import { UnrealCorePlugin } from "./unreal.js";

/**
 * Stages executables, runtimes, console assets, and licenses.
 */
export class Distribution {
    constructor(paths, toolchain, filesystem, profile, cargoProfile) {
        this.paths = paths;
        this.toolchain = toolchain;
        this.filesystem = filesystem;
        this.profile = profile;
        this.cargoProfile = cargoProfile;
        this.licenses = new ThirdPartyLicenses(paths);
        this.unrealCore = new UnrealCorePlugin(
            paths,
            toolchain,
            filesystem,
            cargoProfile,
        );
    }

    async stage(hasAgent) {
        const agentOutput = path.join(this.paths.distRoot, "agent");
        const brokerOutput = path.join(this.paths.distRoot, "broker");
        const consoleOutput = path.join(this.paths.distRoot, "console");
        const libraryOutput = path.join(this.paths.distRoot, "lib");

        await this.filesystem.removeDirectory(this.paths.distRoot, this.paths.root);

        const outputs = [brokerOutput, consoleOutput, libraryOutput];
        if (hasAgent) {
            outputs.push(agentOutput);
        }

        await Promise.all(outputs.map((directory) => mkdir(directory, { recursive: true })));

        const cargoOutput = path.join(this.paths.root, "target", this.cargoProfile);
        if (hasAgent) {
            await copyFile(
                path.join(cargoOutput, this.filesystem.executableName("agent")),
                path.join(agentOutput, this.filesystem.executableName("agent")),
            );
        }

        await copyFile(
            path.join(cargoOutput, this.filesystem.executableName("broker")),
            path.join(brokerOutput, this.filesystem.executableName("broker")),
        );

        const runtimeFiles = await this.collectRuntimeFiles([
            path.join(this.paths.ffmpegDir, "bin"),
        ]);

        for (const [name, source] of runtimeFiles) {
            await copyFile(source, path.join(libraryOutput, name));
            if (hasAgent) {
                await copyFile(source, path.join(agentOutput, name));
            }
        }

        await cp(path.join(this.paths.consoleDir, "dist"), consoleOutput, {
            recursive: true,
        });

        await cp(path.join(this.paths.consoleDir, "dist"), path.join(brokerOutput, "console"), {
            recursive: true,
        });

        await copyFile(
            path.join(this.paths.root, "LICENSE"),
            path.join(this.paths.distRoot, "LICENSE"),
        );

        const licenseOutput = await this.licenses.stage();
        const unrealCoreOutput = await this.unrealCore.stage();

        const manifest = {
            builtAt: new Date().toISOString(),
            profile: this.profile,
            platform: process.platform,
            architecture: process.arch,
            agent: hasAgent ? this.paths.relative(agentOutput) : undefined,
            broker: this.paths.relative(brokerOutput),
            console: this.paths.relative(consoleOutput),
            libraries: this.paths.relative(libraryOutput),
            unrealCore: this.paths.relative(unrealCoreOutput),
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
        // host. Only DLLs needed by the embedded Agent payload or shared
        // library namespace are collected.
        const wanted = /^(rtc|av(?:codec|util)|sw(?:resample|scale)).*\.dll$/i;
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
