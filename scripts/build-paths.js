import path from "node:path";

/**
 * Resolves repository-relative paths used by the build pipeline.
 */
export class BuildPaths {
    constructor(root) {
        this.root = root;
        this.distRoot = path.join(root, "dist");
        const appsDir = path.join(root, "app");
        this.brokerDir = path.join(appsDir, "broker");
        this.coreCxxDir = path.join(root, "core", "cxx");
        this.streamerCxxDir = path.join(this.coreCxxDir, "streamer");
        this.streamerBuildDir = path.join(this.streamerCxxDir, "build");
        this.thirdPartyDir = path.join(root, "third_party");
        this.depotToolsDir = path.join(this.thirdPartyDir, "depot_tools");
        this.depotToolsBootstrapDir = path.join(this.depotToolsDir, "bootstrap");
        this.webRtcRoot = path.join(this.thirdPartyDir, "webrtc");
        this.webRtcSourceDir = path.join(this.webRtcRoot, "src");
        this.ffmpegDir = path.join(this.thirdPartyDir, "ffmpeg");
        this.rtxVideoSdkDir = path.join(this.thirdPartyDir, "rtx-video-sdk");
    }

    /**
     * Returns the Cargo output directory for one profile.
     */
    cargoOutput(profile) {
        return path.join(this.root, "target", profile);
    }

    /**
     * Returns a manifest-friendly path relative to the repository root.
     */
    relative(target) {
        return path.relative(this.root, target).replaceAll("\\", "/");
    }
}
