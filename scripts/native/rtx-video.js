import { existsSync } from "node:fs";
import { mkdir, rename, rm } from "node:fs/promises";
import path from "node:path";

import { RTX_VIDEO_SDK_ARCHIVE, RTX_VIDEO_SDK_URL } from "./versions.js";

/**
 * Downloads and extracts NVIDIA's portable RTX Video SDK archive.
 */
export class RtxVideoDependency {
    constructor(paths, filesystem) {
        this.paths = paths;
        this.filesystem = filesystem;
    }

    async setup() {
        if (await this.usable(this.paths.rtxVideoSdkDir)) {
            console.log(`NVIDIA RTX Video SDK: ${this.paths.rtxVideoSdkDir}`);

            return;
        }

        const archive = path.join(this.paths.thirdPartyDir, RTX_VIDEO_SDK_ARCHIVE);
        const partial = `${archive}.part`;
        const staging = path.join(this.paths.thirdPartyDir, "rtx-video-sdk-extract");

        await mkdir(this.paths.thirdPartyDir, { recursive: true });
        await rm(archive, { force: true });
        await this.filesystem.downloadFile(RTX_VIDEO_SDK_URL, partial);
        await rename(partial, archive);

        await this.filesystem.removeDirectory(staging, this.paths.thirdPartyDir);
        await this.filesystem.extractArchive(archive, staging);

        if (!(await this.usable(staging))) {
            throw new Error("unexpected NVIDIA RTX Video SDK archive layout");
        }

        await this.filesystem.removeDirectory(
            this.paths.rtxVideoSdkDir,
            this.paths.thirdPartyDir,
        );
        await rename(staging, this.paths.rtxVideoSdkDir);
        await rm(archive, { force: true });
        await rm(partial, { force: true });

        console.log(`NVIDIA RTX Video SDK: ${this.paths.rtxVideoSdkDir}`);
    }

    async usable(directory) {
        if (!directory) {
            return false;
        }

        return (
            existsSync(path.join(directory, "include", "nvsdk_ngx.h")) &&
            existsSync(path.join(directory, "include", "nvsdk_ngx_defs_vsr.h")) &&
            existsSync(
                path.join(directory, "lib", "Windows", "x64", "nvsdk_ngx_s.lib"),
            ) &&
            existsSync(
                path.join(
                    directory,
                    "bin",
                    "Windows",
                    "x64",
                    "rel",
                    "nvngx_vsr.dll",
                ),
            ) &&
            existsSync(path.join(directory, "NVIDIA_RTX_Video_SDK_License.pdf"))
        );
    }
}
