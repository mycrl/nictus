import path from "node:path";

/**
 * Resolves repository-relative paths used by the build pipeline.
 */
export class BuildPaths {
    constructor(root) {
        this.root = root;
        this.distRoot = path.join(root, "dist");
        this.appsDir = path.join(root, "apps");
        this.consoleDir = path.join(this.appsDir, "console");
        this.coreCxxDir = path.join(root, "core", "sender", "cxx");
        this.streamerCxxDir = path.join(this.coreCxxDir, "streamer");
        this.streamerBuildDir = path.join(this.streamerCxxDir, "build");
        this.thirdPartyDir = path.join(root, "third_party");
        this.streamerThirdPartyDir = this.thirdPartyDir;
        this.depotToolsDir = path.join(this.streamerThirdPartyDir, "depot_tools");
        this.depotToolsBootstrapDir = path.join(this.depotToolsDir, "bootstrap");
        this.webRtcRoot = path.join(this.streamerThirdPartyDir, "webrtc");
        this.webRtcSourceDir = path.join(this.webRtcRoot, "src");
        this.ffmpegDir = path.join(this.streamerThirdPartyDir, "ffmpeg");
        this.convertThirdPartyDir = this.thirdPartyDir;
        this.libplaceboSourceDir = path.join(this.convertThirdPartyDir, "libplacebo");
        this.libplaceboBuildDir = path.join(this.convertThirdPartyDir, "libplacebo-build");
        this.libplaceboInstallDir = path.join(this.convertThirdPartyDir, "libplacebo-install");
        this.libplaceboInstallMarker = path.join(this.libplaceboInstallDir, ".nictus-build.json");
    }

    /**
     * Returns a manifest-friendly path relative to the repository root.
     */
    relative(target) {
        return path.relative(this.root, target).replaceAll("\\", "/");
    }
}
