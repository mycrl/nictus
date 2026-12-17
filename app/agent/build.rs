fn main() {
    #[cfg(target_os = "windows")]
    {
        println!("cargo:rustc-link-arg-bin=agent-worker=/EXPORT:NvOptimusEnablement,DATA");
        println!(
            "cargo:rustc-link-arg-bin=agent-worker=/EXPORT:AmdPowerXpressRequestHighPerformance,DATA"
        );
    }
}
