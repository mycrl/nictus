import { existsSync } from "node:fs";
import { readdir, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import process from "node:process";

/**
 * Filesystem operations shared by dependency setup and distribution staging.
 */
export class FileSystem {
    constructor(toolchain) {
        this.toolchain = toolchain;
    }

    async downloadFile(url, destination) {
        const curl = this.toolchain.findExecutable("curl", ["--version"]);
        if (curl) {
            this.toolchain.run(curl, [
                "--location",
                "--fail",
                "--retry",
                "5",
                "--retry-delay",
                "2",
                "--continue-at",
                "-",
                "--output",
                destination,
                url,
            ]);

            return;
        }

        const response = await fetch(url);
        if (!response.ok) {
            throw new Error(`download failed with HTTP ${response.status}: ${url}`);
        }

        await writeFile(destination, Buffer.from(await response.arrayBuffer()));
    }

    async extractArchive(archive, destination) {
        if (process.platform === "win32") {
            this.toolchain.runPowerShellScript(
                `Add-Type -AssemblyName System.IO.Compression.FileSystem; ` +
                    `[System.IO.Compression.ZipFile]::ExtractToDirectory(` +
                    `'${archive.replaceAll("'", "''")}', ` +
                    `'${destination.replaceAll("'", "''")}')`,
            );

            return;
        }

        this.toolchain.run("tar", ["-xf", archive, "-C", destination]);
    }

    async listFiles(directory) {
        const files = [];
        let entries;
        try {
            entries = await readdir(directory, { withFileTypes: true });
        } catch {
            return files;
        }

        for (const entry of entries) {
            const candidate = path.join(directory, entry.name);
            if (entry.isDirectory()) {
                files.push(...(await this.listFiles(candidate)));
            } else if (entry.isFile()) {
                files.push(candidate);
            }
        }

        return files;
    }

    async listTopLevelFiles(directory) {
        try {
            return (await readdir(directory, { withFileTypes: true }))
                .filter((entry) => entry.isFile())
                .map((entry) => path.join(directory, entry.name));
        } catch {
            return [];
        }
    }

    async removeDirectory(target, parent) {
        if (!existsSync(target)) {
            return;
        }

        const relative = path.relative(path.resolve(parent), path.resolve(target));
        if (!relative || relative.startsWith("..") || path.isAbsolute(relative)) {
            throw new Error(`refusing to remove path outside ${parent}: ${target}`);
        }

        await rm(target, { recursive: true, force: true });
    }

    importLibraryName(name) {
        return process.platform === "win32" ? `${name}.lib` : `lib${name}.a`;
    }

    executableName(name) {
        return process.platform === "win32" ? `${name}.exe` : name;
    }
}
