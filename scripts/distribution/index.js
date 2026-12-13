import { existsSync } from "node:fs";
import { copyFile, cp, mkdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import process from "node:process";

import { DevelopmentCertificates } from "./certificates.js";
import { ThirdPartyLicenses } from "./licenses.js";

/**
 * Stages executables, runtimes, console assets, licenses, and certificates.
 */
export class Distribution {
    constructor(paths, toolchain, filesystem, profile, cargoProfile) {
        this.paths = paths;
        this.toolchain = toolchain;
        this.filesystem = filesystem;
        this.profile = profile;
        this.cargoProfile = cargoProfile;
        this.licenses = new ThirdPartyLicenses(paths);
    }

    async stage(hasAgent) {
        const agentOutput = path.join(this.paths.distRoot, "agent");
        const brokerOutput = path.join(this.paths.distRoot, "broker");
        const consoleOutput = path.join(this.paths.distRoot, "console");
        const libraryOutput = path.join(this.paths.distRoot, "lib");
        const agentConfig = path.join(agentOutput, "agent.toml");
        const existingAgentConfig =
            hasAgent && existsSync(agentConfig) ? await readFile(agentConfig) : undefined;

        await this.filesystem.removeDirectory(this.paths.distRoot, this.paths.root);

        const outputs = [brokerOutput, consoleOutput, libraryOutput];
        if (hasAgent) {
            outputs.push(agentOutput);
        }

        await Promise.all(outputs.map((directory) => mkdir(directory, { recursive: true })));

        const cargoOutput = path.join(this.paths.root, "target", this.cargoProfile);
        if (hasAgent) {
            // Treat the staged configuration as user-owned after the first
            // build. Rebuilding should never discard local Agent settings.
            if (existingAgentConfig === undefined) {
                await copyFile(
                    path.join(this.paths.appsDir, "agent", "agent.toml"),
                    agentConfig,
                );
            } else {
                await writeFile(agentConfig, existingAgentConfig);
            }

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

        const certificates = await new DevelopmentCertificates(
            this.paths.root,
            this.toolchain,
        ).stage(brokerOutput, hasAgent ? agentOutput : undefined);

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
            agent: hasAgent ? this.paths.relative(agentOutput) : undefined,
            broker: this.paths.relative(brokerOutput),
            console: this.paths.relative(consoleOutput),
            libraries: this.paths.relative(libraryOutput),
            licenses: this.paths.relative(licenseOutput),
            certificates,
            runtimes: Array.from(runtimeFiles.keys()).sort(),
        };

        await writeFile(
            path.join(this.paths.distRoot, "manifest.json"),
            `${JSON.stringify(manifest, null, 4)}\n`,
        );
    }

    async collectRuntimeFiles(directories) {
        // Format, filter, device, shader, and CRT libraries are linked into the
        // host. Only DLLs needed beside the agent or in the shared library
        // namespace are staged.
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
