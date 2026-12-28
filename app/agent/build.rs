fn main() {
    #[cfg(target_os = "windows")]
    {
        // Mark the high-performance GPU request symbols as exported data so
        // NVIDIA Optimus and AMD PowerXpress can read them from the executable.
        println!("cargo:rustc-link-arg=/EXPORT:NvOptimusEnablement,DATA");
        println!("cargo:rustc-link-arg=/EXPORT:AmdPowerXpressRequestHighPerformance,DATA");
    }
}
