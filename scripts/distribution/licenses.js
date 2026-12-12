import { existsSync } from "node:fs";
import { copyFile, mkdir, writeFile } from "node:fs/promises";
import path from "node:path";

import { FFMPEG_ARCHIVE, LIBPLACEBO_VERSION, WEBRTC_BRANCH } from "../native/versions.js";

/**
 * Copies third-party notices into the staged distribution.
 */
export class ThirdPartyLicenses {
    constructor(paths) {
        this.paths = paths;
    }

    async stage() {
        const licenseOutput = path.join(this.paths.distRoot, "licenses");
        await mkdir(licenseOutput, { recursive: true });

        const licenses = [
            ["FFmpeg", path.join(this.paths.ffmpegDir, "LICENSE.txt"), "ffmpeg.txt"],
            ["libplacebo", path.join(this.paths.libplaceboSourceDir, "LICENSE"), "libplacebo.txt"],
            ["WebRTC", path.join(this.paths.webRtcSourceDir, "LICENSE"), "webrtc.txt"],
            [
                "Shaderc",
                path.join(
                    this.paths.convertThirdPartyDir,
                    "vcpkg-static-installed",
                    "share",
                    "shaderc",
                    "copyright",
                ),
                "shaderc.txt",
            ],
            [
                "SPIRV-Cross",
                path.join(
                    this.paths.convertThirdPartyDir,
                    "vcpkg-static-installed",
                    "share",
                    "spirv-cross",
                    "copyright",
                ),
                "spirv-cross.txt",
            ],
            [
                "SPIRV-Tools",
                path.join(
                    this.paths.convertThirdPartyDir,
                    "vcpkg-static-installed",
                    "share",
                    "spirv-tools",
                    "copyright",
                ),
                "spirv-tools.txt",
            ],
            [
                "glslang",
                path.join(
                    this.paths.convertThirdPartyDir,
                    "vcpkg-static-installed",
                    "share",
                    "glslang",
                    "copyright",
                ),
                "glslang.txt",
            ],
        ];

        for (const [name, source, destination] of licenses) {
            if (!existsSync(source)) {
                throw new Error(
                    `${name} license is missing at ${source}; run \`node build.js setup\``,
                );
            }

            await copyFile(source, path.join(licenseOutput, destination));
        }

        await writeFile(
            path.join(licenseOutput, "SOURCES.md"),
            [
                "# Third-Party C++ Components",
                "",
                `- FFmpeg: ${FFMPEG_ARCHIVE}`,
                `- libplacebo: ${LIBPLACEBO_VERSION} (https://code.videolan.org/videolan/libplacebo)`,
                `- WebRTC: ${WEBRTC_BRANCH} (https://webrtc.googlesource.com/src)`,
                "- Shaderc, SPIRV-Cross, SPIRV-Tools, glslang: vcpkg",
                "",
            ].join("\n"),
        );

        return licenseOutput;
    }
}
