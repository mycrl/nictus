use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

type BuildResult<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn build_convert() -> BuildResult<()> {
    println!("cargo:rerun-if-changed=cxx/convert");
    println!("cargo:rerun-if-env-changed=LIBPLACEBO_DIR");
    println!("cargo:rerun-if-env-changed=FFMPEG_DIR");

    let out_dir = PathBuf::from(env::var("OUT_DIR")?);
    let ffmpeg_dir = env::var("FFMPEG_DIR")?;
    let libplacebo_dir = env::var("LIBPLACEBO_DIR")?;

    println!(
        "cargo:rustc-link-search=native={}",
        joined(&ffmpeg_dir, "lib")
    );

    println!(
        "cargo:rustc-link-search=native={}",
        joined(&libplacebo_dir, "lib")
    );

    println!("cargo:rustc-link-lib=static=libplacebo");
    for library in [
        "shaderc",
        "glslang",
        "SPIRV-Tools-opt",
        "SPIRV-Tools",
        "shaderc_util",
        "spirv-cross-c",
        "spirv-cross-core",
        "spirv-cross-glsl",
        "spirv-cross-hlsl",
        "spirv-cross-msl",
        "spirv-cross-cpp",
        "spirv-cross-reflect",
        "spirv-cross-util",
    ] {
        println!("cargo:rustc-link-lib=static={library}");
    }

    println!("cargo:rustc-link-lib=dylib=swresample");
    println!("cargo:rustc-link-lib=dylib=avutil");
    println!("cargo:rustc-link-lib=dylib=d3d11");
    println!("cargo:rustc-link-lib=dylib=dxgi");
    println!("cargo:rustc-link-lib=dylib=shlwapi");
    println!("cargo:rustc-link-lib=dylib=version");

    cc::Build::new()
        .file("cxx/convert/convert.cpp")
        .cpp(true)
        .warnings(false)
        .static_crt(true)
        .define("PL_STATIC", None)
        .include("cxx/convert")
        .include(joined(&ffmpeg_dir, "include"))
        .include(joined(&libplacebo_dir, "include"))
        .compile("placebo_convert");

    bindgen::Builder::default()
        .default_enum_style(bindgen::EnumVariation::Rust {
            non_exhaustive: false,
        })
        .generate_comments(true)
        .clang_arg("-fparse-all-comments")
        .prepend_enum_name(false)
        .size_t_is_usize(true)
        .header("cxx/convert/convert.h")
        .generate()?
        .write_to_file(out_dir.join("convert_bindings.rs"))?;

    Ok(())
}

fn build_streamer() -> BuildResult<()> {
    println!("cargo:rerun-if-changed=cxx/streamer");
    println!("cargo:rerun-if-env-changed=FFMPEG_DIR");
    println!("cargo:rerun-if-env-changed=WEBRTC_DIR");

    if env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return Err(
            io::Error::other("the streamer C++ build currently supports Windows only").into(),
        );
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR")?);
    let ffmpeg_dir = env::var("FFMPEG_DIR").map_err(|error| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("FFMPEG_DIR is not set: {error}"),
        )
    })?;
    let webrtc_src = env::var("WEBRTC_DIR").map_err(|error| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("WEBRTC_DIR is not set: {error}"),
        )
    })?;
    let config = "Release";
    let webrtc_out = Path::new(&webrtc_src).join("out").join(config);
    let webrtc_lib = webrtc_out.join("obj").join("webrtc.lib");

    if !webrtc_lib.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "WebRTC static library is missing at {}; run `node build.js setup`",
                webrtc_lib.display()
            ),
        )
        .into());
    }

    {
        let mut sources = fs::read_dir("cxx/streamer")?
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "cpp"))
            .collect::<Vec<_>>();

        sources.sort();
        if sources.is_empty() {
            return Err(io::Error::other("no streamer C++ sources were found").into());
        }

        let mut build = cc::Build::new();
        build
            .cpp(true)
            .std("c++20")
            .warnings(false)
            .static_crt(true)
            .define("LIBRTC_STATIC", None)
            .define(if config == "Debug" { "DEBUG" } else { "NDEBUG" }, None)
            .define(
                "DYNAMIC_ANNOTATIONS_ENABLED",
                if config == "Debug" {
                    Some("1")
                } else {
                    Some("0")
                },
            )
            .include("cxx/streamer")
            .include(
                Path::new(&webrtc_src)
                    .join("third_party")
                    .join("libyuv")
                    .join("include"),
            )
            .include(
                Path::new(&webrtc_src)
                    .join("third_party")
                    .join("abseil-cpp"),
            )
            .include(&webrtc_src)
            .include(Path::new(&webrtc_src).join("out").join(config).join("gen"))
            .include(Path::new(&ffmpeg_dir).join("include"))
            .flag("/utf-8")
            .flag("/bigobj")
            .flag("/EHsc");

        for (name, value) in [
            ("_CONSOLE", None),
            ("USE_AURA", Some("1")),
            ("_HAS_EXCEPTIONS", Some("0")),
            ("__STD_C", None),
            ("_CRT_RAND_S", None),
            ("_CRT_SECURE_NO_DEPRECATE", None),
            ("_SCL_SECURE_NO_DEPRECATE", None),
            ("_ATL_NO_OPENGL", None),
            ("_WINDOWS", None),
            ("CERT_CHAIN_PARA_HAS_EXTRA_FIELDS", None),
            ("PSAPI_VERSION", Some("2")),
            ("WIN32", None),
            ("_SECURE_ATL", None),
            ("__WRL_NO_DEFAULT_LIB__", None),
            ("WINAPI_FAMILY", Some("WINAPI_FAMILY_DESKTOP_APP")),
            ("WIN10", Some("_WIN32_WINNT_WIN10")),
            ("WIN32_LEAN_AND_MEAN", None),
            ("NOMINMAX", None),
            ("_UNICODE", None),
            ("UNICODE", None),
            ("NTDDI_VERSION", Some("NTDDI_WIN10_RS2")),
            ("_WIN32_WINNT", Some("0x0A00")),
            ("WINVER", Some("0x0A00")),
            ("NVALGRIND", None),
            ("WEBRTC_ENABLE_PROTOBUF", Some("1")),
            ("WEBRTC_INCLUDE_INTERNAL_AUDIO_DEVICE", None),
            ("RTC_ENABLE_VP9", None),
            ("RTC_ENABLE_H265", None),
            ("WEBRTC_HAVE_SCTP", None),
            ("WEBRTC_LIBRARY_IMPL", None),
            ("WEBRTC_NON_STATIC_TRACE_EVENT_HANDLERS", Some("0")),
            ("WEBRTC_WIN", None),
            ("ABSL_ALLOCATOR_NOTHROW", Some("1")),
            ("_HAS_ITERATOR_DEBUGGING", Some("0")),
        ] {
            build.define(name, value);
        }

        for source in sources {
            build.file(source);
        }

        build.compile("nictus_streamer_cxx");
    }

    {
        println!(
            "cargo:rustc-link-search=native={}",
            webrtc_out.join("obj").display()
        );

        println!(
            "cargo:rustc-link-search=native={}",
            Path::new(&ffmpeg_dir).join("lib").display()
        );

        println!("cargo:rustc-link-lib=static=webrtc");
        println!("cargo:rustc-link-lib=dylib=avcodec");
        println!("cargo:rustc-link-lib=dylib=avutil");

        for library in [
            "d3d11",
            "dxgi",
            "winmm",
            "secur32",
            "msdmo",
            "dmoguids",
            "wmcodecdspuuid",
            "iphlpapi",
            "dbghelp",
        ] {
            println!("cargo:rustc-link-lib=dylib={library}");
        }
    }

    {
        bindgen::Builder::default()
            .default_enum_style(bindgen::EnumVariation::Rust {
                non_exhaustive: false,
            })
            .generate_comments(true)
            .clang_arg("-DLIBRTC_STATIC")
            .clang_arg("-fparse-all-comments")
            .prepend_enum_name(false)
            .size_t_is_usize(true)
            .header("cxx/streamer/rtc.h")
            .generate()?
            .write_to_file(out_dir.join("streamer_bindings.rs"))?;
    }

    Ok(())
}

fn joined(root: &str, next: &str) -> String {
    Path::new(root)
        .join(next)
        .to_str()
        .expect("CXX dependency paths must be valid UTF-8")
        .replace("\\\\?\\", "")
        .replace('\\', "/")
}

fn main() -> BuildResult<()> {
    build_convert()?;
    build_streamer()?;

    Ok(())
}
