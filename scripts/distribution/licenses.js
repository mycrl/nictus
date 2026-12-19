import { existsSync } from "node:fs";
import { copyFile, mkdir, writeFile } from "node:fs/promises";
import path from "node:path";

import {
    FFMPEG_ARCHIVE,
    RTX_VIDEO_SDK_VERSION,
    WEBRTC_BRANCH,
} from "../native/versions.js";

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
            [
                "NVIDIA RTX Video SDK",
                path.join(this.paths.rtxVideoSdkDir, "NVIDIA_RTX_Video_SDK_License.pdf"),
                "nvidia-rtx-video-sdk.pdf",
            ],
            ["WebRTC", path.join(this.paths.webRtcSourceDir, "LICENSE"), "webrtc.txt"],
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
                `- NVIDIA RTX Video SDK: ${RTX_VIDEO_SDK_VERSION} (https://developer.nvidia.com/rtx-video-sdk)`,
                `- WebRTC: ${WEBRTC_BRANCH} (https://webrtc.googlesource.com/src)`,
                "",
            ].join("\n"),
        );

        return licenseOutput;
    }
}
