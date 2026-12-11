export const FFMPEG_ARCHIVE = "ffmpeg-n8.1-latest-win64-lgpl-shared-8.1.zip";
export const FFMPEG_URL =
    `https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/` +
    `latest/${FFMPEG_ARCHIVE}`;

export const LIBPLACEBO_VERSION = "v7.387.0";
export const VCPKG_TRIPLET = "x64-windows-static";

export const WEBRTC_BRANCH = "branch-heads/8037";
export const WEBRTC_ARGS = {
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
