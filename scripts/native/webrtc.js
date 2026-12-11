import { existsSync } from "node:fs";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";

import { WEBRTC_ARGS, WEBRTC_BRANCH } from "./versions.js";

const WEBRTC_PROFILE = "Release";

/**
 * Prepares the patched WebRTC native archive consumed by the Rust streamer.
 */
export class WebRtcDependency {
    constructor(paths, toolchain) {
        this.paths = paths;
        this.toolchain = toolchain;
        this.outputDirectory = path.join(paths.webRtcSourceDir, "out", WEBRTC_PROFILE);
        this.library = path.join(this.outputDirectory, "obj", "webrtc.lib");
        this.buildStamp = path.join(this.outputDirectory, ".nictus-webrtc-build.json");
    }

    isPrepared() {
        return existsSync(this.library);
    }

    async setup() {
        const expectedBuild = JSON.stringify({
            branch: WEBRTC_BRANCH,
            args: WEBRTC_ARGS,
        });

        const build = existsSync(this.buildStamp)
            ? await readFile(this.buildStamp, "utf8")
            : undefined;

        if (!existsSync(this.library) || build !== expectedBuild) {
            if (!existsSync(path.join(this.paths.depotToolsDir, "fetch.bat"))) {
                await mkdir(this.paths.streamerThirdPartyDir, { recursive: true });
                this.toolchain.run("git", [
                    "clone",
                    "https://chromium.googlesource.com/chromium/tools/depot_tools.git",
                    this.paths.depotToolsDir,
                ]);
            }

            const environment = this.depotToolsEnvironment();
            if (!existsSync(path.join(this.paths.depotToolsDir, "python3_bin_reldir.txt"))) {
                this.toolchain.runCmd("win_tools.bat", [], {
                    cwd: this.paths.depotToolsBootstrapDir,
                    env: environment,
                });
                if (!existsSync(path.join(this.paths.depotToolsDir, "python3_bin_reldir.txt"))) {
                    throw new Error(
                        "depot_tools initialization did not produce python3_bin_reldir.txt",
                    );
                }
            }

            const sourceExists = existsSync(path.join(this.paths.webRtcSourceDir, ".git"));
            if (!sourceExists) {
                await mkdir(this.paths.webRtcRoot, { recursive: true });
                this.toolchain.runCmd("fetch.bat", ["--nohooks", "webrtc"], {
                    cwd: this.paths.webRtcRoot,
                    env: environment,
                });
            }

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
                this.toolchain.run("git", ["checkout", WEBRTC_BRANCH], {
                    cwd: this.paths.webRtcSourceDir,
                    env: environment,
                });

                this.toolchain.runCmd("gclient.bat", ["sync"], {
                    cwd: this.paths.webRtcSourceDir,
                    env: environment,
                });
            }

            await this.patchSources();

            const gnArgs = Object.entries(WEBRTC_ARGS)
                .map(([name, value]) => `${name}=${value}`)
                .join(" ");
            this.toolchain.runCmd("gn.bat", ["gen", `out/${WEBRTC_PROFILE}`, `--args=${gnArgs}`], {
                cwd: this.paths.webRtcSourceDir,
                env: environment,
            });

            await this.toolchain.setGeneratedEnvironmentVariable(
                this.outputDirectory,
                "VSLANG",
                "1033",
            );

            await this.toolchain.ensureWindowsSdkEnvironment(this.outputDirectory);

            this.toolchain.runCmd("ninja.bat", ["-C", `out/${WEBRTC_PROFILE}`], {
                cwd: this.paths.webRtcSourceDir,
                env: environment,
            });

            await writeFile(this.buildStamp, expectedBuild);
        }

        if (!existsSync(this.library)) {
            throw new Error(`WebRTC ${WEBRTC_PROFILE} build is incomplete`);
        }

        console.log(`WebRTC ${WEBRTC_PROFILE}: ${this.outputDirectory}`);
    }

    depotToolsEnvironment() {
        return this.toolchain.toolEnvironment(
            [this.paths.depotToolsDir, this.paths.depotToolsBootstrapDir],
            {
                DEPOT_TOOLS_UPDATE: "0",
                DEPOT_TOOLS_WIN_TOOLCHAIN: "0",
                PYTHONIOENCODING: "utf-8",
                PYTHONUTF8: "1",
                VSLANG: "1033",
            },
        );
    }

    async patchSources() {
        const rtpConfig = path.join(this.paths.webRtcSourceDir, "call", "rtp_config.cc");
        if (!existsSync(rtpConfig)) {
            return;
        }

        const source = await readFile(rtpConfig, "utf8");
        const patched = source.replace(
            "stream_config.rtx.emplace();",
            "stream_config.rtx.emplace(RtpStreamConfig::Rtx{});",
        );

        if (patched !== source) {
            await writeFile(rtpConfig, patched);
        }
    }
}
