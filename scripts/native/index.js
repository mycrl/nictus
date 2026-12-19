import { FfmpegDependency } from "./ffmpeg.js";
import { RtxVideoDependency } from "./rtx-video.js";
import { WebRtcDependency } from "./webrtc.js";

/**
 * Coordinates all native dependencies required by the streaming binaries.
 */
export class NativeDependencies {
    constructor(paths, toolchain, filesystem) {
        this.paths = paths;
        this.ffmpeg = new FfmpegDependency(paths, toolchain, filesystem);
        this.rtxVideo = new RtxVideoDependency(paths, filesystem);
        this.webRtc = new WebRtcDependency(paths, toolchain);
    }

    async setupNative() {
        await this.webRtc.setup();
        await this.ffmpeg.setup();
        await this.rtxVideo.setup();
    }

    async assertPrepared() {
        if (!this.webRtc.isPrepared()) {
            throw new Error("WebRTC is not prepared; run `node build.js setup`");
        }

        if (!(await this.ffmpeg.usable(this.paths.ffmpegDir))) {
            throw new Error("FFmpeg is not prepared; run `node build.js setup`");
        }

        if (!(await this.rtxVideo.usable(this.paths.rtxVideoSdkDir))) {
            throw new Error("NVIDIA RTX Video SDK is not prepared; run `node build.js setup`");
        }
    }
}
