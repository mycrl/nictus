import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { copyFile, cp, mkdir, readFile, readdir, rename, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

import { Argument, Command } from "commander";

type BuildCommand = "setup" | "build" | "gateway";
type CargoProfile = "debug" | "release";
type SourceTarget = readonly [source: string, target: string];
/**
 * Ordered operations executed by `BuildTask.perform`.
 *
 * Copy operations create missing target directories automatically. `exec`
 * invokes an executable directly, `execCmd` supports Windows command shims,
 * and `call` is reserved for dynamic work that cannot be expressed as data.
 */
type BuildOperation =
    | readonly ["mkdir", readonly string[]]
    | readonly ["copy", readonly SourceTarget[]]
    | readonly ["copyDirectories", readonly SourceTarget[]]
    | readonly ["write", string, string | Uint8Array]
    | readonly ["rename", string, string]
    | readonly ["remove", string, string]
    | readonly ["removeFile", string]
    | readonly ["download", string, string]
    | readonly ["extract", string, string]
    | readonly ["exec", string, readonly string[], RunOptions?]
    | readonly ["execCmd", string, readonly string[], RunOptions?]
    | readonly ["call", () => Promise<void> | void];

interface RawCommandOptions {
    clean?: boolean;
    debug?: boolean;
    skipConsole?: boolean;
    skipInstall?: boolean;
    skipNative?: boolean;
    skipRust?: boolean;
}

interface BuildOptions {
    clean: boolean;
    debug: boolean;
    skipConsole: boolean;
    skipInstall: boolean;
    skipNative: boolean;
    skipRust: boolean;
}

interface CommandSelection {
    command: BuildCommand;
    options: BuildOptions;
}

interface ProcessOptions {
    cwd?: string;
    env?: NodeJS.ProcessEnv;
}

interface RunOptions extends ProcessOptions {
    log?: boolean;
}

function parseCommandLine(argv: string[]): CommandSelection {
    const cli = new Command()
        .name("build.ts")
        .description("Build the gateway everywhere and prepare Windows SDK distribution artifacts")
        .usage("[command] [options]")
        .addArgument(
            new Argument("[command]", "operation to run")
                .choices(["setup", "build", "gateway"])
                .default("build"),
        )
        .option("--debug", "build Rust artifacts with the Debug profile")
        .option("--skip-install", "reuse the installed JavaScript dependencies")
        .option("--skip-console", "reuse the existing WebAssembly and console build")
        .option("--skip-native", "skip native host dependencies and artifacts")
        .option("--skip-rust", "skip all Rust host builds")
        .option("--clean", "remove generated distribution and native build output first")
        .showSuggestionAfterError()
        .addHelpText(
            "after",
            `
Examples:
  node build.ts
  node build.ts build --debug
  node build.ts setup --skip-install
  node build.ts gateway
  bash -lc "yarn install --frozen-lockfile && node build.ts gateway"
`,
        )
        .parse(argv);

    const options = cli.opts<RawCommandOptions>();

    return {
        command: (cli.processedArgs[0] as BuildCommand | undefined) ?? "build",
        options: {
            clean: options.clean ?? false,
            debug: options.debug ?? false,
            skipConsole: options.skipConsole ?? false,
            skipInstall: options.skipInstall ?? false,
            skipNative: options.skipNative ?? false,
            skipRust: options.skipRust ?? false,
        },
    };
}

/**
 * Resolves repository-relative paths used by the build pipeline.
 */
class BuildPaths {
    root: string;
    distRoot: string;
    appsDir: string;
    consoleDir: string;
    coreCxxDir: string;
    rtcBuildDir: string;
    rtcThirdPartyDir: string;
    depotToolsDir: string;
    depotToolsBootstrapDir: string;
    webRtcRoot: string;
    webRtcSourceDir: string;
    ffmpegDir: string;

    constructor(root: string) {
        this.root = root;
        this.distRoot = path.join(root, "dist");
        this.appsDir = path.join(root, "app");
        this.consoleDir = path.join(this.appsDir, "console");
        this.coreCxxDir = path.join(root, "core", "sender", "cxx");
        this.rtcBuildDir = path.join(this.coreCxxDir, "build");
        this.rtcThirdPartyDir = path.join(root, "third_party");
        this.depotToolsDir = path.join(this.rtcThirdPartyDir, "depot_tools");
        this.depotToolsBootstrapDir = path.join(this.depotToolsDir, "bootstrap");
        this.webRtcRoot = path.join(this.rtcThirdPartyDir, "webrtc");
        this.webRtcSourceDir = path.join(this.webRtcRoot, "src");
        this.ffmpegDir = path.join(this.rtcThirdPartyDir, "ffmpeg");
    }

    /**
     * Returns a manifest-friendly path relative to the repository root.
     */
    relative(target: string): string {
        return path.relative(this.root, target).replaceAll("\\", "/");
    }
}

/**
 * Runs external build tools and resolves host-specific toolchain paths.
 *
 * Windows builds use PowerShell so `.cmd` and `.bat` launchers and Visual
 * Studio environment scripts behave consistently. Unix hosts execute commands
 * directly, which keeps gateway builds usable from Bash on Linux and macOS.
 */
class Toolchain {
    root: string;

    constructor(root: string) {
        this.root = root;
    }

    runCmd(file: string, commandArgs: readonly string[], options: RunOptions = {}): void {
        console.log(`> ${file} ${commandArgs.join(" ")}`);

        if (process.platform === "win32") {
            this.runPowerShellScript(
                `& ${[file, ...commandArgs]
                    .map((value) => `'${value.replaceAll("'", "''")}'`)
                    .join(" ")}; exit $LASTEXITCODE`,
                {
                    ...options,
                    log: false,
                },
            );
        } else {
            this.run(file, commandArgs, {
                ...options,
                log: false,
            });
        }
    }

    run(file: string, commandArgs: readonly string[], options: RunOptions = {}): void {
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

    runPowerShellScript(script: string, options: RunOptions = {}): void {
        this.run(
            path.join(
                process.env.SystemRoot ?? "C:\\Windows",
                "System32",
                "WindowsPowerShell",
                "v1.0",
                "powershell.exe",
            ),
            ["-NoProfile", "-NonInteractive", "-Command", script],
            options,
        );
    }
}

/**
 * Executes declarative build plans and owns shared filesystem/process operations.
 */
class BuildTask {
    paths: BuildPaths;
    toolchain: Toolchain;

    constructor(paths: BuildPaths, toolchain: Toolchain) {
        this.paths = paths;
        this.toolchain = toolchain;
    }

    async phase(name: string, operations: readonly BuildOperation[]): Promise<void> {
        console.log(`\n[${name}]`);

        await this.perform(operations);
    }

    async perform(operations: readonly BuildOperation[]): Promise<void> {
        for (const operation of operations) {
            switch (operation[0]) {
                case "mkdir": {
                    await Promise.all(
                        operation[1].map((directory) => mkdir(directory, { recursive: true })),
                    );

                    break;
                }
                case "copy": {
                    await Promise.all(
                        operation[1].map(async ([source, target]) => {
                            await mkdir(path.dirname(target), { recursive: true });
                            await copyFile(source, target);
                        }),
                    );

                    break;
                }
                case "copyDirectories": {
                    await Promise.all(
                        operation[1].map(async ([source, target]) => {
                            await mkdir(path.dirname(target), { recursive: true });
                            await cp(source, target, { recursive: true });
                        }),
                    );

                    break;
                }
                case "write": {
                    await mkdir(path.dirname(operation[1]), { recursive: true });
                    await writeFile(operation[1], operation[2]);

                    break;
                }
                case "rename": {
                    await mkdir(path.dirname(operation[2]), { recursive: true });
                    await rename(operation[1], operation[2]);

                    break;
                }
                case "remove": {
                    const target = operation[1];
                    const parent = operation[2];
                    if (!existsSync(target)) {
                        break;
                    }

                    const relative = path.relative(path.resolve(parent), path.resolve(target));
                    if (!relative || relative.startsWith("..") || path.isAbsolute(relative)) {
                        throw new Error(`refusing to remove path outside ${parent}: ${target}`);
                    }

                    await rm(target, { recursive: true, force: true });

                    break;
                }
                case "removeFile":
                    await rm(operation[1], { force: true });

                    break;
                case "download": {
                    const response = await fetch(operation[1]);
                    if (!response.ok) {
                        throw new Error(
                            `download failed with HTTP ${response.status}: ${operation[1]}`,
                        );
                    }

                    await mkdir(path.dirname(operation[2]), { recursive: true });
                    await writeFile(operation[2], Buffer.from(await response.arrayBuffer()));

                    break;
                }
                case "extract": {
                    if (process.platform === "win32") {
                        this.toolchain.runPowerShellScript(
                            `Expand-Archive -LiteralPath '${operation[1].replaceAll("'", "''")}' ` +
                                `-DestinationPath '${operation[2].replaceAll("'", "''")}' -Force`,
                        );
                    } else {
                        this.toolchain.run("tar", ["-xf", operation[1], "-C", operation[2]]);
                    }

                    break;
                }
                case "exec":
                    this.toolchain.run(operation[1], operation[2], operation[3]);

                    break;
                case "execCmd":
                    this.toolchain.runCmd(operation[1], operation[2], operation[3]);

                    break;
                case "call":
                    await operation[1]();

                    break;
                default: {
                    const unsupported: never = operation;
                    throw new Error(`unsupported build operation: ${JSON.stringify(unsupported)}`);
                }
            }
        }
    }

    async listFiles(directory: string): Promise<string[]> {
        const files: string[] = [];

        try {
            const entries = await readdir(directory, { withFileTypes: true });
            for (const entry of entries) {
                const candidate = path.join(directory, entry.name);
                if (entry.isDirectory()) {
                    files.push(...(await this.listFiles(candidate)));
                } else if (entry.isFile()) {
                    files.push(candidate);
                }
            }
        } catch {
            return files;
        }

        return files;
    }

    executableName(name: string): string {
        return process.platform === "win32" ? `${name}.exe` : name;
    }
}

/**
 * Prepares the FFmpeg shared runtime and import libraries.
 */
class FfmpegDependency extends BuildTask {
    async setup(): Promise<void> {
        if (process.platform !== "win32") {
            const external = process.env.FFMPEG_DIR;
            if (!external || !(await this.usable(external))) {
                throw new Error("set FFMPEG_DIR to an existing FFmpeg shared installation");
            }

            return;
        }

        if (await this.usable(this.paths.ffmpegDir)) {
            console.log(`FFmpeg: ${this.paths.ffmpegDir}`);

            return;
        }

        const archiveName = "ffmpeg-n9.1-latest-win64-lgpl-shared-9.1.zip";
        const archive = path.join(this.paths.rtcThirdPartyDir, archiveName);
        const partial = `${archive}.part`;
        const staging = path.join(this.paths.rtcThirdPartyDir, "ffmpeg-extract");

        const prepare: BuildOperation[] = [["mkdir", [this.paths.rtcThirdPartyDir]]];
        if (!existsSync(archive)) {
            prepare.push(
                [
                    "download",
                    `https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/` +
                        `latest/${archiveName}`,
                    partial,
                ],
                ["rename", partial, archive],
            );
        }

        prepare.push(
            ["remove", staging, this.paths.rtcThirdPartyDir],
            ["mkdir", [staging]],
            ["extract", archive, staging],
        );

        await this.perform(prepare);

        const entries = (await readdir(staging, { withFileTypes: true }))
            .filter((entry) => entry.isDirectory())
            .map((entry) => path.join(staging, entry.name));
        const extracted = entries[0];
        if (entries.length !== 1 || !extracted || !(await this.usable(extracted))) {
            throw new Error("unexpected FFmpeg archive layout");
        }

        await this.perform([
            ["remove", this.paths.ffmpegDir, this.paths.rtcThirdPartyDir],
            ["rename", extracted, this.paths.ffmpegDir],
            ["remove", staging, this.paths.rtcThirdPartyDir],
            ["removeFile", archive],
        ]);

        console.log(`FFmpeg: ${this.paths.ffmpegDir}`);
    }

    async usable(directory?: string): Promise<boolean> {
        if (!directory) {
            return false;
        }

        const d3d11Header = path.join(directory, "include", "libavutil", "hwcontext_d3d11va.h");
        if (!existsSync(d3d11Header)) {
            return false;
        }

        const versionHeader = await readFile(
            path.join(directory, "include", "libavcodec", "version_major.h"),
            "utf8",
        ).catch(() => "");
        if (!/#define\s+LIBAVCODEC_VERSION_MAJOR\s+63\b/.test(versionHeader)) {
            return false;
        }

        const header = await readFile(d3d11Header, "utf8");
        const deviceContextStart = header.indexOf("typedef struct AVD3D11VADeviceContext");
        const deviceContextEnd = header.indexOf("} AVD3D11VADeviceContext;", deviceContextStart);
        if (
            deviceContextStart < 0 ||
            deviceContextEnd < 0 ||
            !header.slice(deviceContextStart, deviceContextEnd).includes("BindFlags")
        ) {
            return false;
        }

        const importPrefix = process.platform === "win32" ? "" : "lib";
        const importSuffix = process.platform === "win32" ? ".lib" : ".a";
        const binaries = await readdir(path.join(directory, "bin"), {
            withFileTypes: true,
        })
            .then((entries) => entries.filter((entry) => entry.isFile()).map((entry) => entry.name))
            .catch(() => []);

        return (
            existsSync(path.join(directory, "include", "libavcodec", "avcodec.h")) &&
            existsSync(path.join(directory, "lib", `${importPrefix}avcodec${importSuffix}`)) &&
            existsSync(path.join(directory, "lib", `${importPrefix}avutil${importSuffix}`)) &&
            binaries.some((file) => file.toLowerCase().endsWith(".dll"))
        );
    }
}

/**
 * Prepares the patched WebRTC native archive consumed by the Rust rtc module.
 */
class WebRtcDependency extends BuildTask {
    outputDirectory: string;
    library: string;
    buildStamp: string;

    constructor(paths: BuildPaths, toolchain: Toolchain) {
        super(paths, toolchain);
        this.outputDirectory = path.join(paths.webRtcSourceDir, "out", "Release");
        this.library = path.join(this.outputDirectory, "obj", "webrtc.lib");
        this.buildStamp = path.join(this.outputDirectory, ".nictus-webrtc-build.json");
    }

    isPrepared(): boolean {
        return existsSync(this.library);
    }

    async setup(): Promise<void> {
        const branch = "branch-heads/8037";
        const profile = "Release";
        const args: Record<string, boolean> = {
            is_debug: false,
            is_component_build: false,
            use_lld: false,
            treat_warnings_as_errors: false,
            use_rtti: true,
            rtc_include_tests: false,
            rtc_build_examples: false,
            use_custom_libcxx: false,
            rtc_use_h264: false,
            rtc_use_h265: true,
        };

        const expectedBuild = JSON.stringify({
            branch,
            args,
        });

        const build = existsSync(this.buildStamp)
            ? await readFile(this.buildStamp, "utf8")
            : undefined;

        if (!existsSync(this.library) || build !== expectedBuild) {
            const environment: NodeJS.ProcessEnv = {
                ...process.env,
                DEPOT_TOOLS_UPDATE: "0",
                DEPOT_TOOLS_WIN_TOOLCHAIN: "0",
                PYTHONIOENCODING: "utf-8",
                PYTHONUTF8: "1",
                VSLANG: "1033",
                PATH: Array.from(
                    new Set(
                        [
                            this.paths.depotToolsDir,
                            this.paths.depotToolsBootstrapDir,
                            ...(process.env.PATH ?? "").split(path.delimiter),
                        ].filter(Boolean),
                    ),
                ).join(path.delimiter),
            };

            const pythonReady = path.join(this.paths.depotToolsDir, "python3_bin_reldir.txt");
            const sourceExists = existsSync(path.join(this.paths.webRtcSourceDir, ".git"));
            const prepare: BuildOperation[] = [];

            if (!existsSync(path.join(this.paths.depotToolsDir, "fetch.bat"))) {
                prepare.push(
                    ["mkdir", [this.paths.rtcThirdPartyDir]],
                    [
                        "exec",
                        "git",
                        [
                            "clone",
                            "https://chromium.googlesource.com/chromium/tools/depot_tools.git",
                            this.paths.depotToolsDir,
                        ],
                    ],
                );
            }

            if (!existsSync(pythonReady)) {
                prepare.push(
                    [
                        "execCmd",
                        "win_tools.bat",
                        [],
                        {
                            cwd: this.paths.depotToolsBootstrapDir,
                            env: environment,
                        },
                    ],
                    [
                        "call",
                        () => {
                            if (!existsSync(pythonReady)) {
                                throw new Error(
                                    "depot_tools initialization did not produce python3_bin_reldir.txt",
                                );
                            }
                        },
                    ],
                );
            }

            if (!sourceExists) {
                prepare.push(
                    ["mkdir", [this.paths.webRtcRoot]],
                    [
                        "execCmd",
                        "fetch.bat",
                        ["--nohooks", "webrtc"],
                        {
                            cwd: this.paths.webRtcRoot,
                            env: environment,
                        },
                    ],
                );
            }

            await this.perform(prepare);

            const dependenciesReady = [
                path.join(this.paths.webRtcSourceDir, "third_party", "protobuf", "BUILD.gn"),
                path.join(
                    this.paths.webRtcSourceDir,
                    "third_party",
                    "rust",
                    "cxx",
                    "chromium_integration",
                    "rust_cxx.gni",
                ),
            ].every((dependency) => existsSync(dependency));
            if (!sourceExists || !dependenciesReady) {
                await this.perform([
                    [
                        "exec",
                        "git",
                        ["checkout", branch],
                        {
                            cwd: this.paths.webRtcSourceDir,
                            env: environment,
                        },
                    ],
                    [
                        "execCmd",
                        "gclient.bat",
                        ["sync"],
                        {
                            cwd: this.paths.webRtcSourceDir,
                            env: environment,
                        },
                    ],
                ]);
            }

            const gnArgs = Object.entries(args)
                .map(([name, value]) => `${name}=${value}`)
                .join(" ");

            const rtpConfig = path.join(this.paths.webRtcSourceDir, "call", "rtp_config.cc");
            if (existsSync(rtpConfig)) {
                const source = await readFile(rtpConfig, "utf8");
                const patched = source.replace(
                    "stream_config.rtx.emplace();",
                    "stream_config.rtx.emplace(RtpStreamConfig::Rtx{});",
                );

                if (patched !== source) {
                    await writeFile(rtpConfig, patched);
                }
            }

            await this.perform([
                [
                    "execCmd",
                    "gn.bat",
                    ["gen", `out/${profile}`, `--args=${gnArgs}`],
                    {
                        cwd: this.paths.webRtcSourceDir,
                        env: environment,
                    },
                ],
            ]);

            const windowsKits = path.join(
                process.env.ProgramFilesX86 ?? "C:\\Program Files (x86)",
                "Windows Kits",
                "10",
            );

            const libRoot = path.join(windowsKits, "Lib");
            const version = (
                await readdir(libRoot, {
                    withFileTypes: true,
                })
            )
                .filter((entry) => entry.isDirectory())
                .map((entry) => entry.name)
                .sort((left, right) => right.localeCompare(left, undefined, { numeric: true }))
                .find((candidate) =>
                    existsSync(path.join(libRoot, candidate, "um", "x64", "advapi32.lib")),
                );
            if (!version) {
                throw new Error("Windows SDK libraries were not found");
            }

            const includePaths = ["ucrt", "um", "shared", "winrt", "cppwinrt"].map((name) =>
                path.join(windowsKits, "Include", version, name),
            );

            for (const architecture of ["x86", "x64"]) {
                const environmentFile = path.join(
                    this.outputDirectory,
                    `environment.${architecture}`,
                );

                if (!existsSync(environmentFile)) {
                    continue;
                }

                const entries = (await readFile(environmentFile, "utf8"))
                    .split("\0")
                    .filter(Boolean)
                    .filter((entry) => !entry.toLowerCase().startsWith("vslang="));
                entries.push("VSLANG=1033");

                const additions: Array<[string, string, string[]]> = [
                    ["INCLUDE", ";", includePaths],
                    [
                        "LIB",
                        ";",
                        [
                            path.join(libRoot, version, "ucrt", architecture),
                            path.join(libRoot, version, "um", architecture),
                        ],
                    ],
                    [
                        "PATH",
                        path.delimiter,
                        [path.join(windowsKits, "bin", version, architecture)],
                    ],
                ];

                for (const [name, separator, values] of additions) {
                    const index = entries.findIndex((entry) =>
                        entry.toLowerCase().startsWith(`${name.toLowerCase()}=`),
                    );

                    const merged = (index >= 0 ? entries[index].slice(name.length + 1) : "")
                        .split(separator)
                        .filter(Boolean);
                    for (const value of values) {
                        if (!merged.includes(value)) {
                            merged.push(value);
                        }
                    }

                    const entry = `${name}=${merged.join(separator)}`;
                    if (index >= 0) {
                        entries[index] = entry;
                    } else {
                        entries.push(entry);
                    }
                }

                await writeFile(environmentFile, `${entries.join("\0")}\0\0`);
            }

            await this.perform([
                [
                    "execCmd",
                    "ninja.bat",
                    ["-C", `out/${profile}`],
                    {
                        cwd: this.paths.webRtcSourceDir,
                        env: environment,
                    },
                ],
                ["write", this.buildStamp, expectedBuild],
            ]);
        }

        if (!existsSync(this.library)) {
            throw new Error(`WebRTC ${profile} build is incomplete`);
        }

        console.log(`WebRTC ${profile}: ${this.outputDirectory}`);
    }
}

/**
 * Copies third-party notices into the staged distribution.
 */
class ThirdPartyLicenses extends BuildTask {
    output: string;

    constructor(paths: BuildPaths, toolchain: Toolchain) {
        super(paths, toolchain);

        this.output = path.join(paths.distRoot, "licenses");
    }

    async stage(): Promise<void> {
        const licenseOutput = this.output;

        const licenses: Array<[name: string, source: string, target: string]> = [
            [
                "FFmpeg",
                path.join(this.paths.ffmpegDir, "LICENSE.txt"),
                path.join(licenseOutput, "ffmpeg.txt"),
            ],
            [
                "WebRTC",
                path.join(this.paths.webRtcSourceDir, "LICENSE"),
                path.join(licenseOutput, "webrtc.txt"),
            ],
        ];

        for (const [name, source] of licenses) {
            if (!existsSync(source)) {
                throw new Error(
                    `${name} license is missing at ${source}; run \`node build.ts setup\``,
                );
            }
        }

        await this.perform([
            ["copy", licenses.map(([, source, target]): SourceTarget => [source, target])],
            [
                "write",
                path.join(licenseOutput, "SOURCES.md"),
                [
                    "# Third-Party C++ Components",
                    "",
                    "- FFmpeg: ffmpeg-n9.1-latest-win64-lgpl-shared-9.1.zip",
                    "- WebRTC: branch-heads/8037 (https://webrtc.googlesource.com/src)",
                    "",
                ].join("\n"),
            ],
        ]);
    }
}

/**
 * Stages the Unreal Core sender Plugin, native ABI, import library, and DLLs.
 */
class UnrealCorePlugin extends BuildTask {
    cargoProfile: CargoProfile;
    output: string;

    constructor(paths: BuildPaths, toolchain: Toolchain, cargoProfile: CargoProfile) {
        super(paths, toolchain);

        this.cargoProfile = cargoProfile;
        this.output = path.join(paths.distRoot, "plugins", "unreal", "NictusCore");
    }

    async stage(): Promise<void> {
        const pluginSource = path.join(this.paths.root, "plugins", "unreal", "NictusCore");
        const pluginOutput = this.output;
        const thirdPartyRoot = path.join(pluginOutput, "ThirdParty", "Nictus");
        const includeOutput = path.join(thirdPartyRoot, "Include");
        const nictusIncludeOutput = path.join(includeOutput, "nictus");
        const libraryOutput = path.join(thirdPartyRoot, "Lib", "Win64");
        const runtimeOutput = path.join(thirdPartyRoot, "Bin", "Win64");

        await this.perform([
            [
                "copy",
                [
                    [
                        path.join(pluginSource, "NictusCore.uplugin"),
                        path.join(pluginOutput, "NictusCore.uplugin"),
                    ],
                    [path.join(pluginSource, "README.md"), path.join(pluginOutput, "README.md")],
                    [path.join(this.paths.root, "LICENSE"), path.join(pluginOutput, "LICENSE")],
                ],
            ],
            [
                "copyDirectories",
                [[path.join(pluginSource, "Source"), path.join(pluginOutput, "Source")]],
            ],
        ]);

        const header = path.join(this.paths.root, "core", "sender", "include", "nictus.h");
        const sharedRingHeader = path.join(
            pluginSource,
            "Native",
            "include",
            "nictus",
            "d3d12-shared-ring.h",
        );

        const exports = Array.from(
            new Set(
                Array.from(
                    (await readFile(header, "utf8")).matchAll(/\bnictus_core_[a-z0-9_]+(?=\s*\()/g),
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
        const bundledDlltool = path.join(
            process.env.ProgramFiles ?? "C:\\Program Files",
            "LLVM",
            "bin",
            "llvm-dlltool.exe",
        );

        const wantedRuntime = /^(avcodec|avutil|swresample|swscale).*\.dll$/i;
        const runtimeFiles = (await this.listFiles(path.join(this.paths.ffmpegDir, "bin")))
            .filter((runtime) => wantedRuntime.test(path.basename(runtime)))
            .map(
                (runtime): SourceTarget => [
                    runtime,
                    path.join(runtimeOutput, path.basename(runtime)),
                ],
            );

        await this.perform([
            [
                "write",
                definition,
                [
                    "LIBRARY nictus-core.dll",
                    "EXPORTS",
                    ...exports.map((name) => `    ${name}`),
                    "",
                ].join("\n"),
            ],
            [
                "exec",
                existsSync(bundledDlltool) ? bundledDlltool : "llvm-dlltool",
                ["-m", "i386:x86-64", "-D", "nictus-core.dll", "-d", definition, "-l", library],
            ],
            [
                "copy",
                [
                    [header, path.join(includeOutput, "nictus.h")],
                    [sharedRingHeader, path.join(nictusIncludeOutput, "d3d12-shared-ring.h")],
                    [library, path.join(libraryOutput, "nictus-core.lib")],
                    [
                        path.join(targetOutput, "nictus_core.dll"),
                        path.join(runtimeOutput, "nictus-core.dll"),
                    ],
                ],
            ],
            ["copy", runtimeFiles],
        ]);
    }
}

/**
 * Stages the Unreal Agent bridge Plugin and its Rust C ABI artifacts.
 */
class UnrealAgentBridgePlugin extends BuildTask {
    cargoProfile: CargoProfile;
    output: string;

    constructor(paths: BuildPaths, toolchain: Toolchain, cargoProfile: CargoProfile) {
        super(paths, toolchain);

        this.cargoProfile = cargoProfile;
        this.output = path.join(paths.distRoot, "plugins", "unreal", "NictusAgentBridge");
    }

    async stage(): Promise<void> {
        const pluginSource = path.join(this.paths.root, "plugins", "unreal", "NictusAgentBridge");
        const pluginOutput = this.output;
        const thirdPartyRoot = path.join(pluginOutput, "ThirdParty", "AgentBridge");
        const includeOutput = path.join(thirdPartyRoot, "Include");
        const libraryOutput = path.join(thirdPartyRoot, "Lib", "Win64");
        const runtimeOutput = path.join(thirdPartyRoot, "Bin", "Win64");

        await this.perform([
            [
                "copy",
                [
                    [
                        path.join(pluginSource, "NictusAgentBridge.uplugin"),
                        path.join(pluginOutput, "NictusAgentBridge.uplugin"),
                    ],
                    [path.join(pluginSource, "README.md"), path.join(pluginOutput, "README.md")],
                    [path.join(this.paths.root, "LICENSE"), path.join(pluginOutput, "LICENSE")],
                ],
            ],
            [
                "copyDirectories",
                [[path.join(pluginSource, "Source"), path.join(pluginOutput, "Source")]],
            ],
        ]);

        const header = path.join(
            this.paths.root,
            "crates",
            "agent-bridge",
            "include",
            "nictus_agent_bridge.h",
        );

        const exports = Array.from(
            new Set(
                Array.from(
                    (await readFile(header, "utf8")).matchAll(
                        /\bnictus_agent_bridge_[a-z0-9_]+(?=\s*\()/g,
                    ),
                    (match) => match[0],
                ),
            ),
        );

        if (exports.length === 0) {
            throw new Error("agent bridge header contains no exported functions");
        }

        const targetOutput = path.join(this.paths.root, "target", this.cargoProfile);
        const definition = path.join(targetOutput, "nictus-agent-bridge.def");
        const library = path.join(targetOutput, "nictus-agent-bridge.lib");
        const bundledDlltool = path.join(
            process.env.ProgramFiles ?? "C:\\Program Files",
            "LLVM",
            "bin",
            "llvm-dlltool.exe",
        );

        await this.perform([
            [
                "write",
                definition,
                [
                    "LIBRARY nictus_agent_bridge.dll",
                    "EXPORTS",
                    ...exports.map((name) => `    ${name}`),
                    "",
                ].join("\n"),
            ],
            [
                "exec",
                existsSync(bundledDlltool) ? bundledDlltool : "llvm-dlltool",
                [
                    "-m",
                    "i386:x86-64",
                    "-D",
                    "nictus_agent_bridge.dll",
                    "-d",
                    definition,
                    "-l",
                    library,
                ],
            ],
            [
                "copy",
                [
                    [header, path.join(includeOutput, "nictus_agent_bridge.h")],
                    [library, path.join(libraryOutput, "nictus-agent-bridge.lib")],
                    [
                        path.join(targetOutput, "nictus_agent_bridge.dll"),
                        path.join(runtimeOutput, "nictus_agent_bridge.dll"),
                    ],
                ],
            ],
        ]);
    }
}

/**
 * Stages executables, runtimes, console assets, and licenses.
 */
class Distribution extends BuildTask {
    profile: "Debug" | "Release";
    cargoProfile: CargoProfile;
    licenses: ThirdPartyLicenses;
    unrealCore: UnrealCorePlugin;
    unrealAgentBridge: UnrealAgentBridgePlugin;

    constructor(
        paths: BuildPaths,
        toolchain: Toolchain,
        profile: "Debug" | "Release",
        cargoProfile: CargoProfile,
    ) {
        super(paths, toolchain);
        this.profile = profile;
        this.cargoProfile = cargoProfile;
        this.licenses = new ThirdPartyLicenses(paths, toolchain);
        this.unrealCore = new UnrealCorePlugin(paths, toolchain, cargoProfile);
        this.unrealAgentBridge = new UnrealAgentBridgePlugin(paths, toolchain, cargoProfile);
    }

    async stage(hasAgent: boolean): Promise<void> {
        const agentOutput = path.join(this.paths.distRoot, "agent");
        const agentConfig = path.join(agentOutput, "agent.json");
        const brokerOutput = path.join(this.paths.distRoot, "broker");
        const consoleOutput = path.join(this.paths.distRoot, "console");
        const libraryOutput = path.join(this.paths.distRoot, "lib");
        const trainerOutput = path.join(this.paths.distRoot, "trainer");
        const trainerModelsOutput = path.join(trainerOutput, "models");
        const trainerCheckpointsOutput = path.join(trainerOutput, "checkpoints");
        const agentConfigContents = hasAgent
            ? await readFile(
                  existsSync(agentConfig)
                      ? agentConfig
                      : path.join(this.paths.appsDir, "agent", "agent.json"),
              )
            : undefined;

        // Format, filter, device, shader, and CRT libraries are linked into the
        // host. Only DLLs needed by the embedded Agent payload or shared
        // library namespace are collected.
        const runtimeBinaries = (await this.listFiles(path.join(this.paths.ffmpegDir, "bin")))
            .map((file) => [path.basename(file), file] as const)
            .sort(([left], [right]) => left.localeCompare(right));
        const runtimeFiles = runtimeBinaries.filter(([name]) =>
            /^(rtc|av(?:codec|util)|sw(?:resample|scale)).*\.dll$/i.test(name),
        );
        const trainerRuntimeFiles = runtimeBinaries.filter(([name]) =>
            /^(av(?:codec|format|util)|sw(?:resample|scale)).*\.dll$/i.test(name),
        );
        const trainerEntries = existsSync(trainerOutput)
            ? await readdir(trainerOutput, { withFileTypes: true })
            : [];
        const trainerManagedFiles = trainerEntries
            .filter(
                (entry) =>
                    entry.isFile() &&
                    /^(?:nictus-(?:trainer|validate)\.exe|(?:av(?:codec|format|util)|sw(?:resample|scale)|rtc).*\.dll)$/i.test(
                        entry.name,
                    ),
            )
            .map((entry) => path.join(trainerOutput, entry.name));

        const outputs = [
            brokerOutput,
            consoleOutput,
            libraryOutput,
            trainerOutput,
            trainerModelsOutput,
            trainerCheckpointsOutput,
        ];
        if (hasAgent) {
            outputs.push(agentOutput);
        }

        const cargoOutput = path.join(this.paths.root, "target", this.cargoProfile);
        const files: SourceTarget[] = [
            [
                path.join(cargoOutput, this.executableName("broker")),
                path.join(brokerOutput, this.executableName("broker")),
            ],
            [
                path.join(cargoOutput, this.executableName("nictus-trainer")),
                path.join(trainerOutput, this.executableName("nictus-trainer")),
            ],
            [
                path.join(cargoOutput, this.executableName("nictus-validate")),
                path.join(trainerOutput, this.executableName("nictus-validate")),
            ],
            [path.join(this.paths.root, "LICENSE"), path.join(this.paths.distRoot, "LICENSE")],
        ];

        if (hasAgent) {
            files.push([
                path.join(cargoOutput, this.executableName("agent")),
                path.join(agentOutput, this.executableName("agent")),
            ]);
        }

        for (const [name, source] of runtimeFiles) {
            files.push([source, path.join(libraryOutput, name)]);
            if (hasAgent) {
                files.push([source, path.join(agentOutput, name)]);
            }
        }
        for (const [name, source] of trainerRuntimeFiles) {
            files.push([source, path.join(trainerOutput, name)]);
        }

        const stage: BuildOperation[] = [];
        for (const generatedDirectory of [
            agentOutput,
            brokerOutput,
            consoleOutput,
            libraryOutput,
            path.join(this.paths.distRoot, "licenses"),
            path.join(this.paths.distRoot, "plugins"),
        ]) {
            stage.push(["remove", generatedDirectory, this.paths.distRoot]);
        }
        for (const file of trainerManagedFiles) {
            stage.push(["removeFile", file]);
        }

        stage.push(
            ["mkdir", outputs],
            ["copy", files],
            [
                "copyDirectories",
                [
                    [path.join(this.paths.consoleDir, "dist"), consoleOutput],
                    [path.join(this.paths.consoleDir, "dist"), path.join(brokerOutput, "console")],
                ],
            ],
        );

        if (agentConfigContents !== undefined) {
            stage.push(["write", agentConfig, agentConfigContents]);
        }

        const manifest = {
            builtAt: new Date().toISOString(),
            profile: this.profile,
            platform: process.platform,
            architecture: process.arch,
            agent: hasAgent ? this.paths.relative(agentOutput) : undefined,
            broker: this.paths.relative(brokerOutput),
            console: this.paths.relative(consoleOutput),
            libraries: this.paths.relative(libraryOutput),
            trainer: this.paths.relative(trainerOutput),
            trainerModels: this.paths.relative(trainerModelsOutput),
            trainerCheckpoints: this.paths.relative(trainerCheckpointsOutput),
            unrealCore: this.paths.relative(this.unrealCore.output),
            unrealAgentBridge: this.paths.relative(this.unrealAgentBridge.output),
            licenses: this.paths.relative(this.licenses.output),
            runtimes: runtimeFiles.map(([name]) => name),
            trainerRuntimes: trainerRuntimeFiles.map(([name]) => name),
        };

        stage.push(
            ["call", () => this.licenses.stage()],
            ["call", () => this.unrealCore.stage()],
            ["call", () => this.unrealAgentBridge.stage()],
            [
                "write",
                path.join(this.paths.distRoot, "manifest.json"),
                `${JSON.stringify(manifest, null, 4)}\n`,
            ],
        );

        await this.perform(stage);
    }
}

/**
 * Orchestrates dependency setup, host builds, and distribution staging.
 */
class BuildApplication extends BuildTask {
    command: BuildCommand;
    options: BuildOptions;
    ffmpeg: FfmpegDependency;
    webRtc: WebRtcDependency;
    cargoProfile: CargoProfile;
    distribution: Distribution;

    constructor(root: string, selection: CommandSelection) {
        const paths = new BuildPaths(root);
        const toolchain = new Toolchain(root);
        super(paths, toolchain);
        this.command = selection.command;
        this.options = selection.options;
        this.ffmpeg = new FfmpegDependency(paths, toolchain);
        this.webRtc = new WebRtcDependency(paths, toolchain);
        this.cargoProfile = this.options.debug ? "debug" : "release";
        this.distribution = new Distribution(
            paths,
            toolchain,
            this.options.debug ? "Debug" : "Release",
            this.cargoProfile,
        );
    }

    async run(): Promise<void> {
        if (this.command !== "gateway" && process.platform !== "win32") {
            throw new Error(
                "Full SDK, agent, and distribution builds require Windows. " +
                    "Run `node build.ts gateway` on this host.",
            );
        }

        if (this.options.clean) {
            await this.perform([
                ["remove", this.paths.rtcBuildDir, this.paths.coreCxxDir],
            ]);
        }

        if (this.command === "setup") {
            await this.setup();
        } else if (this.command === "build") {
            await this.build();
        } else {
            await this.buildGatewayWasm();
        }
    }

    async setup(): Promise<void> {
        if (!this.options.skipInstall) {
            await this.phase("JavaScript dependencies", [
                ["execCmd", "yarn", ["install", "--frozen-lockfile"]],
            ]);
        }

        await this.phase("Native RTC dependencies", [
            ["call", () => this.webRtc.setup()],
            ["call", () => this.ffmpeg.setup()],
        ]);

        console.log("\nSetup complete.");
    }

    async build(): Promise<void> {
        if (!this.options.skipInstall && !existsSync(path.join(this.paths.root, "node_modules"))) {
            await this.phase("JavaScript dependencies", [
                ["execCmd", "yarn", ["install", "--frozen-lockfile"]],
            ]);
        }

        if (!this.options.skipConsole) {
            await this.buildGatewayWasm();
            await this.phase("Console application", [["execCmd", "yarn", ["build:console"]]]);
        }

        const buildHost = !this.options.skipNative && !this.options.skipRust;
        if (buildHost) {
            if (!this.webRtc.isPrepared()) {
                throw new Error("WebRTC is not prepared; run `node build.ts setup`");
            }

            if (!(await this.ffmpeg.usable(this.paths.ffmpegDir))) {
                throw new Error("FFmpeg is not prepared; run `node build.ts setup`");
            }
        }

        if (!this.options.skipRust) {
            const packages = [
                "-p",
                "nictus-gateway",
                "-p",
                "nictus-broker",
                "-p",
                "nictus-core",
                "-p",
                "nictus-agent-bridge",
                "-p",
                "nictus-trainer-app",
            ];

            if (buildHost) {
                packages.push("-p", "nictus-agent");
            }

            await this.phase("Rust workspace", [
                [
                    "exec",
                    process.env.CARGO ?? "cargo",
                    ["build", "--profile", this.cargoProfile, ...packages],
                    {
                        env: {
                            ...process.env,
                            RUSTFLAGS: [process.env.RUSTFLAGS, "-C target-feature=+crt-static"]
                                .filter(Boolean)
                                .join(" "),
                        },
                    },
                ],
            ]);
        }

        await this.phase("Stage distribution", [
            ["call", () => this.distribution.stage(buildHost)],
        ]);

        console.log(`\nArtifacts: ${this.paths.distRoot}`);
    }

    async buildGatewayWasm(): Promise<void> {
        const operations: BuildOperation[] = [];
        const wasmPack = spawnSync("wasm-pack", ["--version"], {
            stdio: "ignore",
        });

        if (wasmPack.error || wasmPack.status !== 0) {
            operations.push([
                "exec",
                process.env.CARGO ?? "cargo",
                ["install", "wasm-pack", "--locked"],
            ]);
        }

        operations.push(["execCmd", "yarn", ["workspace", "@nictus/gateway", "build"]]);

        await this.phase("WebAssembly Gateway", operations);
    }
}

const root = path.dirname(fileURLToPath(import.meta.url));
await new BuildApplication(root, parseCommandLine(process.argv)).run();
