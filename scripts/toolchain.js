import { spawnSync } from "node:child_process";
import { accessSync, constants, existsSync } from "node:fs";
import { readFile, readdir, writeFile } from "node:fs/promises";
import path from "node:path";
import process from "node:process";

/**
 * Runs external build tools and resolves host-specific toolchain paths.
 *
 * Windows builds use PowerShell so `.cmd` and `.bat` launchers and Visual
 * Studio environment scripts behave consistently. Unix hosts execute commands
 * directly, which keeps gateway builds usable from Bash on Linux and macOS.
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

    runYarn(commandArgs) {
        this.runCmd("yarn", commandArgs);
    }

    runCmd(file, commandArgs, options = {}) {
        console.log(`> ${file} ${commandArgs.join(" ")}`);
        if (this.isWindows()) {
            this.runPowerShellScript(this.powershellCommand(file, commandArgs), {
                ...options,
                log: false,
            });
        } else {
            this.run(file, commandArgs, {
                ...options,
                log: false,
            });
        }
    }

    run(file, commandArgs, options = {}) {
        if (options.log !== false) {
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

    capture(file, commandArgs, options = {}) {
        return spawnSync(file, commandArgs, {
            cwd: options.cwd ?? this.root,
            encoding: options.encoding,
            env: options.env ?? process.env,
            stdio: options.stdio,
        });
    }

    runPowerShellScript(script, options = {}) {
        this.run(
            this.powershellExecutable(),
            ["-NoProfile", "-NonInteractive", "-Command", script],
            options,
        );
    }

    findExecutable(name, versionArgs = ["--version"], fallbackArgs) {
        const candidates = this.executableCandidates(name);
        if (fallbackArgs) {
            candidates.push(...this.executableCandidates(fallbackArgs[0]));
        }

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
        const extensions =
            this.isWindows() && !path.extname(name)
                ? (process.env.PATHEXT ?? ".COM;.EXE;.BAT;.CMD")
                      .split(";")
                      .filter(Boolean)
                : [""];
        const directories = (process.env.PATH ?? "").split(path.delimiter).filter(Boolean);

        for (const directory of directories) {
            const directoryPath = directory.replace(/^"(.*)"$/, "$1");
            for (const extension of extensions) {
                const candidate = path.join(directoryPath, `${name}${extension.toLowerCase()}`);
                if (this.isExecutable(candidate)) {
                    return candidate;
                }
            }
        }

        return undefined;
    }

    findFirstExisting(candidates) {
        return candidates.find((candidate) => candidate && existsSync(candidate));
    }

    async findMeson() {
        const meson = this.findExecutablePath("meson");
        if (meson) {
            return [meson];
        }

        const python =
            this.findExecutablePath("python") ?? this.findExecutablePath("python3");
        if (python) {
            const result = spawnSync(python, ["-c", "import mesonbuild"], {
                stdio: "ignore",
            });

            if (result.status === 0) {
                return [python, "-m", "mesonbuild.mesonmain"];
            }
        }

        throw new Error("Meson was not found; install it with `python -m pip install meson`");
    }

    async findNinja() {
        const executable = this.findExecutable("ninja");
        if (executable) {
            return {
                command: executable,
                paths: [],
            };
        }

        if (!this.isWindows()) {
            return undefined;
        }

        const programFiles = process.env.ProgramFiles ?? "C:\\Program Files";
        const script = [
            `$patterns = @(`,
            `    '${programFiles.replaceAll("'", "''")}\\Microsoft Visual Studio\\*\\*\\Common7\\IDE\\CommonExtensions\\Microsoft\\CMake\\Ninja\\ninja.exe',`,
            `    '${programFiles.replaceAll("'", "''")}\\Microsoft Visual Studio\\*\\Common7\\IDE\\CommonExtensions\\Microsoft\\CMake\\Ninja\\ninja.exe'`,
            `)`,
            `$match = Get-ChildItem -Path $patterns -ErrorAction SilentlyContinue | Select-Object -First 1`,
            `if ($match) { $match.FullName }`,
        ].join("\n");

        const result = spawnSync(
            this.powershellExecutable(),
            ["-NoProfile", "-NonInteractive", "-Command", script],
            { encoding: "utf8" },
        );

        const executablePath = result.status === 0 ? result.stdout.trim() : "";
        if (!executablePath) {
            return undefined;
        }

        return {
            command: path.basename(executablePath),
            paths: [path.dirname(executablePath)],
        };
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
            const candidate = path.join(
                process.env.CARGO_HOME,
                "bin",
                process.platform === "win32" ? "cargo.exe" : "cargo",
            );

            if (existsSync(candidate)) {
                return candidate;
            }
        }

        return "cargo";
    }

    rustEnvironment() {
        const rustFlags = [process.env.RUSTFLAGS, "-C target-feature=+crt-static"]
            .filter(Boolean)
            .join(" ");

        return {
            ...process.env,
            RUSTFLAGS: rustFlags,
        };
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

    isWindows() {
        return process.platform === "win32";
    }

    executableCandidates(name) {
        const candidates = [name];
        if (this.isWindows() && !path.extname(name)) {
            candidates.unshift(`${name}.exe`);
        }

        return candidates;
    }

    isExecutable(candidate) {
        try {
            if (this.isWindows()) {
                return existsSync(candidate);
            }

            accessSync(candidate, constants.X_OK);

            return true;
        } catch {
            return false;
        }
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
