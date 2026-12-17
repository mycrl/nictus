import { createHash } from "node:crypto";
import { existsSync } from "node:fs";
import { copyFile, mkdir, readFile, readdir, writeFile } from "node:fs/promises";
import path from "node:path";
import process from "node:process";

/**
 * Builds the single-file Windows Installer package for the Agent service.
 */
export class AgentInstaller {
    constructor(paths, toolchain, filesystem, distribution, cargoProfile) {
        this.paths = paths;
        this.toolchain = toolchain;
        this.filesystem = filesystem;
        this.distribution = distribution;
        this.cargoProfile = cargoProfile;
    }

    async build() {
        const wix = this.wixExecutable();
        const artifactRoot = path.join(
            this.paths.root,
            "target",
            "agent-msi",
            this.cargoProfile,
        );
        const payloadDir = path.join(artifactRoot, "payload");
        await this.preparePayload(payloadDir);

        const payloadSource = path.join(artifactRoot, "PayloadFiles.wxs");
        await this.writePayloadSource(payloadDir, payloadSource);

        const output = path.join(
            this.paths.root,
            "target",
            this.cargoProfile,
            "nictus-agent-setup.msi",
        );
        await mkdir(path.dirname(output), { recursive: true });
        await mkdir(path.join(artifactRoot, "intermediate"), { recursive: true });

        const version = await this.agentVersion();
        const cargoOutput = path.join(this.paths.root, "target", this.cargoProfile);
        const serviceExe = path.join(cargoOutput, this.filesystem.executableName("agent-service"));

        this.toolchain.run(wix, [
            "build",
            "-arch",
            "x64",
            "-d",
            `ProductVersion=${version}`,
            "-d",
            `AgentServiceExe=${serviceExe}`,
            "-d",
            `ConfigSource=${path.join(this.paths.appsDir, "agent", "agent.toml")}`,
            "-d",
            `PayloadDir=${payloadDir}`,
            "-intermediatefolder",
            path.join(artifactRoot, "intermediate"),
            "-pdbtype",
            "none",
            "-out",
            output,
            path.join(this.paths.appsDir, "agent", "msi", "Product.wxs"),
            payloadSource,
        ]);
    }

    wixExecutable() {
        const programFiles = process.env.ProgramFiles ?? "C:\\Program Files";
        const programFilesX86 = process.env["ProgramFiles(x86)"] ?? "C:\\Program Files (x86)";
        const candidates = [
            process.env.WIX_EXE,
            this.toolchain.findExecutablePath("wix"),
            path.join(programFiles, "WiX Toolset v5.0", "bin", "wix.exe"),
            path.join(programFilesX86, "WiX Toolset v5.0", "bin", "wix.exe"),
        ].filter(Boolean);
        const executable = candidates.find((candidate) => existsSync(candidate));

        if (!executable) {
            throw new Error(
                "WiX Toolset v5 was not found. Install wix-cli-x64.msi or set WIX_EXE.",
            );
        }

        return executable;
    }

    async preparePayload(payloadDir) {
        await this.filesystem.removeDirectory(payloadDir, this.paths.root);
        await mkdir(payloadDir, { recursive: true });

        const cargoOutput = path.join(this.paths.root, "target", this.cargoProfile);
        const serviceExe = path.join(cargoOutput, this.filesystem.executableName("agent-service"));
        const workerExe = path.join(cargoOutput, this.filesystem.executableName("agent-worker"));

        for (const executable of [serviceExe, workerExe]) {
            if (!existsSync(executable)) {
                throw new Error(`required Agent executable was not built: ${executable}`);
            }
        }

        await copyFile(workerExe, path.join(payloadDir, path.basename(workerExe)));

        const runtimeFiles = await this.distribution.collectRuntimeFiles([
            path.join(this.paths.ffmpegDir, "bin"),
        ]);
        for (const [name, source] of runtimeFiles) {
            await copyFile(source, path.join(payloadDir, name));
        }
    }

    async writePayloadSource(payloadDir, output) {
        const names = (await readdir(payloadDir, { withFileTypes: true }))
            .filter((entry) => entry.isFile())
            .map((entry) => entry.name)
            .sort((left, right) => left.localeCompare(right));

        if (!names.includes(this.filesystem.executableName("agent-worker"))) {
            throw new Error("Agent payload does not contain agent-worker");
        }

        const components = names.map((name) => {
            const token = createHash("sha1").update(name).digest("hex").slice(0, 10).toUpperCase();
            const stem = name.replaceAll(/[^A-Za-z0-9_.]/g, "_").slice(0, 45);
            const componentId = `Payload_${stem}_${token}`;
            const fileId = `PayloadFile_${stem}_${token}`;

            return {
                componentId,
                xml: [
                    `            <Component Id="${componentId}" Guid="${this.stableGuid(name)}" Bitness="always64">`,
                    `                <File Id="${fileId}" Source="$(var.PayloadDir)\\${this.xml(name)}" KeyPath="yes" />`,
                    "            </Component>",
                ].join("\n"),
            };
        });

        const references = components
            .map(({ componentId }) => `            <ComponentRef Id="${componentId}" />`)
            .join("\n");
        const source = [
            '<?xml version="1.0" encoding="utf-8"?>',
            '<Wix xmlns="http://wixtoolset.org/schemas/v4/wxs">',
            "    <Fragment>",
            '        <DirectoryRef Id="INSTALLFOLDER">',
            components.map(({ xml }) => xml).join("\n"),
            "        </DirectoryRef>",
            "    </Fragment>",
            "    <Fragment>",
            '        <ComponentGroup Id="AgentRuntimeComponents">',
            references,
            "        </ComponentGroup>",
            "    </Fragment>",
            "</Wix>",
            "",
        ].join("\n");

        await writeFile(output, source, "utf8");
    }

    async agentVersion() {
        const manifest = await readFile(
            path.join(this.paths.appsDir, "agent", "Cargo.toml"),
            "utf8",
        );
        const match = manifest.match(/^version\s*=\s*"([^"]+)"/m);

        if (!match) {
            throw new Error("failed to read nictus-agent package version");
        }

        return match[1];
    }

    stableGuid(name) {
        const bytes = createHash("sha1")
            .update(`nictus-agent-component:${name}`)
            .digest()
            .subarray(0, 16);
        bytes[6] = (bytes[6] & 0x0f) | 0x50;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        const hex = bytes.toString("hex").toUpperCase();

        return [
            hex.slice(0, 8),
            hex.slice(8, 12),
            hex.slice(12, 16),
            hex.slice(16, 20),
            hex.slice(20, 32),
        ].join("-");
    }

    xml(value) {
        return value
            .replaceAll("&", "&amp;")
            .replaceAll("<", "&lt;")
            .replaceAll(">", "&gt;")
            .replaceAll('"', "&quot;")
            .replaceAll("'", "&apos;");
    }
}
