fn main() {
    #[cfg(target_os = "windows")]
    {
        println!("cargo:rustc-link-arg-bin=agent=/EXPORT:NvOptimusEnablement,DATA");
        println!(
            "cargo:rustc-link-arg-bin=agent=/EXPORT:AmdPowerXpressRequestHighPerformance,DATA"
        );
    }
}
