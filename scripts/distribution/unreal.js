import { copyFile, cp, mkdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import process from "node:process";

/**
 * Stages the Unreal Core sender Plugin, native ABI, import library, and DLLs.
 */
export class UnrealCorePlugin {
    constructor(paths, toolchain, filesystem, cargoProfile) {
        this.paths = paths;
        this.toolchain = toolchain;
        this.filesystem = filesystem;
        this.cargoProfile = cargoProfile;
    }

    async stage() {
        const pluginSource = path.join(this.paths.root, "plugins", "unreal");
        const pluginOutput = path.join(this.paths.distRoot, "plugins", "unreal", "NictusCore");
        const thirdPartyRoot = path.join(pluginOutput, "ThirdParty", "Nictus");
        const includeOutput = path.join(thirdPartyRoot, "Include", "nictus");
        const libraryOutput = path.join(thirdPartyRoot, "Lib", "Win64");
        const runtimeOutput = path.join(thirdPartyRoot, "Bin", "Win64");

        await mkdir(pluginOutput, { recursive: true });
        await Promise.all([
            copyFile(
                path.join(pluginSource, "NictusCore.uplugin"),
                path.join(pluginOutput, "NictusCore.uplugin"),
            ),
            copyFile(path.join(pluginSource, "README.md"), path.join(pluginOutput, "README.md")),
            copyFile(path.join(this.paths.root, "LICENSE"), path.join(pluginOutput, "LICENSE")),
            cp(path.join(pluginSource, "Source"), path.join(pluginOutput, "Source"), {
                recursive: true,
            }),
            mkdir(includeOutput, { recursive: true }),
            mkdir(libraryOutput, { recursive: true }),
            mkdir(runtimeOutput, { recursive: true }),
        ]);

        const header = path.join(this.paths.root, "core", "sender", "include", "nictus.h");
        const sharedRingHeader = path.join(
            pluginSource,
            "Native",
            "include",
            "nictus",
            "d3d12-shared-ring.h",
        );
        const headerText = await readFile(header, "utf8");
        const exports = Array.from(
            new Set(
                Array.from(
                    headerText.matchAll(/\bnictus_core_[a-z0-9_]+(?=\s*\()/g),
                    (match) => match[0],
                ),
            ),
        );
        if (exports.length === 0) {
            throw new Error("core header contains no exported functions");
        }

        const targetOutput = path.join(this.paths.root, "target", this.cargoProfile);
        const definition = path.join(targetOutput, "nictus-core.def");
        const library = path.join(targetOutput, "nictus-core.lib");
        await writeFile(
            definition,
            [`LIBRARY nictus-core.dll`, "EXPORTS", ...exports.map((name) => `    ${name}`), ""].join(
                "\n",
            ),
        );

        const dlltool = this.findDlltool();
        this.toolchain.run(dlltool, [
            "-m",
            "i386:x86-64",
            "-D",
            "nictus-core.dll",
            "-d",
            definition,
            "-l",
            library,
        ]);

        await Promise.all([
            copyFile(header, path.join(includeOutput, "nictus.h")),
            copyFile(sharedRingHeader, path.join(includeOutput, "d3d12-shared-ring.h")),
            copyFile(library, path.join(libraryOutput, "nictus-core.lib")),
            copyFile(
                path.join(targetOutput, "nictus_core.dll"),
                path.join(runtimeOutput, "nictus-core.dll"),
            ),
        ]);

        for (const runtime of await this.runtimeFiles()) {
            await copyFile(runtime, path.join(runtimeOutput, path.basename(runtime)));
        }

        return pluginOutput;
    }

    findDlltool() {
        const programFiles = process.env.ProgramFiles ?? "C:\\Program Files";
        const candidate = this.toolchain.findFirstExisting([
            this.toolchain.findExecutablePath("llvm-dlltool"),
            path.join(programFiles, "LLVM", "bin", "llvm-dlltool.exe"),
        ]);
        if (!candidate) {
            throw new Error("llvm-dlltool is required to create the Unreal import library");
        }

        return candidate;
    }

    async runtimeFiles() {
        const directory = path.join(this.paths.ffmpegDir, "bin");
        const wanted = /^(avcodec|avutil|swresample|swscale).*\.dll$/i;

        return (await this.filesystem.listFiles(directory)).filter((file) =>
            wanted.test(path.basename(file)),
        );
    }
}
