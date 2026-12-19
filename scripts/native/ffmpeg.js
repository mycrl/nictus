import { existsSync } from "node:fs";
import { mkdir, readFile, readdir, rename, rm } from "node:fs/promises";
import path from "node:path";

import { FFMPEG_ARCHIVE, FFMPEG_URL } from "./versions.js";

/**
 * Prepares the FFmpeg shared runtime and import libraries.
 */
export class FfmpegDependency {
    constructor(paths, toolchain, filesystem) {
        this.paths = paths;
        this.toolchain = toolchain;
        this.filesystem = filesystem;
    }

    async setup() {
        if (await this.usable(this.paths.ffmpegDir)) {
            console.log(`FFmpeg: ${this.paths.ffmpegDir}`);

            return;
        }

        const archive = path.join(this.paths.thirdPartyDir, FFMPEG_ARCHIVE);
        const partial = `${archive}.part`;
        const staging = path.join(this.paths.thirdPartyDir, "ffmpeg-extract");

        await mkdir(this.paths.thirdPartyDir, { recursive: true });
        await rm(archive, { force: true });
        await this.filesystem.downloadFile(FFMPEG_URL, partial);
        await rename(partial, archive);

        await this.filesystem.removeDirectory(staging, this.paths.thirdPartyDir);
        await mkdir(staging, { recursive: true });
        await this.filesystem.extractArchive(archive, staging);

        const entries = (await readdir(staging, { withFileTypes: true }))
            .filter((entry) => entry.isDirectory())
            .map((entry) => path.join(staging, entry.name));
        if (entries.length !== 1 || !(await this.usable(entries[0]))) {
            throw new Error("unexpected FFmpeg archive layout");
        }

        await this.filesystem.removeDirectory(
            this.paths.ffmpegDir,
            this.paths.thirdPartyDir,
        );

        await rename(entries[0], this.paths.ffmpegDir);
        await this.filesystem.removeDirectory(staging, this.paths.thirdPartyDir);
        await rm(archive, { force: true });

        console.log(`FFmpeg: ${this.paths.ffmpegDir}`);
    }

    async usable(directory) {
        if (!directory) {
            return false;
        }

        const d3d11Header = path.join(directory, "include", "libavutil", "hwcontext_d3d11va.h");
        if (!existsSync(d3d11Header)) {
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

        return (
            existsSync(path.join(directory, "include", "libavcodec", "avcodec.h")) &&
            existsSync(path.join(directory, "lib", "avcodec.lib")) &&
            existsSync(path.join(directory, "lib", "avutil.lib")) &&
            (await this.filesystem.listTopLevelFiles(path.join(directory, "bin"))).some((file) =>
                file.toLowerCase().endsWith(".dll"),
            )
        );
    }
}
