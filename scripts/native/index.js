import { FfmpegDependency } from "./ffmpeg.js";
import { LibplaceboDependency } from "./libplacebo.js";
import { WebRtcDependency } from "./webrtc.js";

/**
 * Coordinates all native dependencies required by the streaming binaries.
 */
export class NativeDependencies {
    constructor(paths, toolchain, filesystem) {
        this.paths = paths;
        this.ffmpeg = new FfmpegDependency(paths, toolchain, filesystem);
        this.libplacebo = new LibplaceboDependency(paths, toolchain, filesystem);
        this.webRtc = new WebRtcDependency(paths, toolchain);
    }

    async setupStreamer() {
        await this.webRtc.setup();
        await this.ffmpeg.setup();
    }

    async setupConvert() {
        await this.libplacebo.setup();
    }

    async assertPrepared() {
        if (!this.webRtc.isPrepared()) {
            throw new Error("WebRTC is not prepared; run `node build.js setup`");
        }

        if (!(await this.ffmpeg.usable(this.paths.ffmpegDir))) {
            throw new Error("FFmpeg is not prepared; run `node build.js setup`");
        }

        if (!(await this.libplacebo.usable())) {
            throw new Error("libplacebo is not prepared; run `node build.js setup`");
        }
    }
}
