import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { readFile, readdir, writeFile } from "node:fs/promises";
import path from "node:path";
import process from "node:process";

/**
 * Runs external build tools and resolves Windows toolchain paths.
 *
 * Batch and command shims are executed through Windows PowerShell so `.cmd`
 * and `.bat` launchers resolve consistently. Native executables run directly.
 */
export class Toolchain {
    constructor(root) {
        this.root = root;
    }

    /**
     * Prints and starts one named build phase.
     */
    async phase(name, task) {
        console.log(`\n[${name}]`);

        return await task();
    }

    run(file, commandArgs, options = {}) {
        if (!options.quiet) {
            console.log(`> ${file} ${commandArgs.join(" ")}`);
        }

        const result = spawnSync(file, commandArgs, {
            cwd: options.cwd ?? this.root,
            env: options.env ?? process.env,
            stdio: "inherit",
        });

        if (result.error) {
            throw result.error;
        }

        if (result.status !== 0) {
            throw new Error(`${file} exited with code ${result.status ?? "unknown"}`);
        }
    }

    runCmd(command, commandArgs, options = {}) {
        console.log(`> ${command} ${commandArgs.join(" ")}`);
        this.runPowerShellScript(this.powershellCommand(command, commandArgs), {
            ...options,
            quiet: true,
        });
    }

    runPowerShellScript(script, options = {}) {
        this.run(
            this.powershellExecutable(),
            ["-NoProfile", "-NonInteractive", "-Command", script],
            options,
        );
    }

    findExecutable(name, versionArgs = ["--version"]) {
        const candidates = path.extname(name) ? [name] : [name, `${name}.exe`];
        for (const candidate of candidates) {
            const result = spawnSync(candidate, versionArgs, { stdio: "ignore" });
            if (!result.error && result.status === 0) {
                return candidate;
            }
        }

        const executablePath = this.findExecutablePath(name);
        if (executablePath) {
            const result = spawnSync(executablePath, versionArgs, { stdio: "ignore" });
            if (!result.error && result.status === 0) {
                return executablePath;
            }
        }

        return undefined;
    }

    findExecutablePath(name) {
        const extensions = path.extname(name)
            ? [""]
            : (process.env.PATHEXT ?? ".COM;.EXE;.BAT;.CMD").split(";").filter(Boolean);
        const directories = (process.env.PATH ?? "")
            .split(path.delimiter)
            .filter(Boolean);

        for (const directory of directories) {
            const directoryPath = directory.replace(/^"(.*)"$/, "$1");
            for (const extension of extensions) {
                const candidate = path.join(directoryPath, `${name}${extension}`);
                if (existsSync(candidate)) {
                    return candidate;
                }
            }
        }

        return undefined;
    }

    toolEnvironment(directories, overrides = {}) {
        const environment = {
            ...process.env,
            ...overrides,
        };
        const searchPaths = [
            ...directories,
            ...(environment.PATH ?? "").split(path.delimiter),
        ].filter(Boolean);
        environment.PATH = Array.from(new Set(searchPaths)).join(path.delimiter);

        return environment;
    }

    async setGeneratedEnvironmentVariable(directory, name, value) {
        for (const architecture of ["x86", "x64"]) {
            const environmentFile = path.join(directory, `environment.${architecture}`);
            if (!existsSync(environmentFile)) {
                continue;
            }

            const prefix = `${name.toLowerCase()}=`;
            const entries = (await readFile(environmentFile, "utf8"))
                .split("\0")
                .filter(Boolean)
                .filter((entry) => !entry.toLowerCase().startsWith(prefix));
            entries.push(`${name}=${value}`);

            await writeFile(environmentFile, `${entries.join("\0")}\0\0`, "utf8");
        }
    }

    async ensureWindowsSdkEnvironment(directory) {
        const windowsKits = path.join(
            process.env.ProgramFilesX86 ?? "C:\\Program Files (x86)",
            "Windows Kits",
            "10",
        );
        const libRoot = path.join(windowsKits, "Lib");
        const versions = (await readdir(libRoot, { withFileTypes: true }))
            .filter((entry) => entry.isDirectory())
            .map((entry) => entry.name)
            .sort((left, right) => right.localeCompare(left, undefined, { numeric: true }));
        const version = versions.find((candidate) =>
            existsSync(path.join(libRoot, candidate, "um", "x64", "advapi32.lib")),
        );

        if (!version) {
            throw new Error("Windows SDK libraries were not found");
        }

        const includePaths = ["ucrt", "um", "shared", "winrt", "cppwinrt"].map((name) =>
            path.join(windowsKits, "Include", version, name),
        );

        for (const architecture of ["x86", "x64"]) {
            const environmentFile = path.join(directory, `environment.${architecture}`);
            if (!existsSync(environmentFile)) {
                continue;
            }

            const entries = (await readFile(environmentFile, "utf8")).split("\0").filter(Boolean);
            this.appendGeneratedEnvironmentPaths(entries, "INCLUDE", includePaths, ";");
            this.appendGeneratedEnvironmentPaths(
                entries,
                "LIB",
                [
                    path.join(libRoot, version, "ucrt", architecture),
                    path.join(libRoot, version, "um", architecture),
                ],
                ";",
            );
            this.appendGeneratedEnvironmentPaths(
                entries,
                "PATH",
                [path.join(windowsKits, "bin", version, architecture)],
                path.delimiter,
            );

            await writeFile(environmentFile, `${entries.join("\0")}\0\0`, "utf8");
        }
    }

    cargoExecutable() {
        if (process.env.CARGO) {
            return process.env.CARGO;
        }

        if (process.env.CARGO_HOME) {
            const candidate = path.join(process.env.CARGO_HOME, "bin", "cargo.exe");
            if (existsSync(candidate)) {
                return candidate;
            }
        }

        return "cargo";
    }

    powershellExecutable() {
        return path.join(
            process.env.SystemRoot ?? "C:\\Windows",
            "System32",
            "WindowsPowerShell",
            "v1.0",
            "powershell.exe",
        );
    }

    powershellCommand(file, commandArgs) {
        const command = [file, ...commandArgs].map(this.powershellQuote).join(" ");

        return `& ${command}; exit $LASTEXITCODE`;
    }

    powershellQuote(value) {
        return `'${value.replaceAll("'", "''")}'`;
    }

    appendGeneratedEnvironmentPaths(entries, name, additions, separator) {
        const index = entries.findIndex((entry) =>
            entry.toLowerCase().startsWith(`${name.toLowerCase()}=`),
        );

        const current = index >= 0 ? entries[index].slice(name.length + 1) : "";
        const values = current.split(separator).filter(Boolean);
        for (const addition of additions) {
            if (!values.includes(addition)) {
                values.push(addition);
            }
        }

        const entry = `${name}=${values.join(separator)}`;
        if (index >= 0) {
            entries[index] = entry;
        } else {
            entries.push(entry);
        }
    }
}
