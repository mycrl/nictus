fn main() {
    println!("cargo:rerun-if-changed=proto/nictus.proto");

    tonic_prost_build::configure()
        .compile_protos(&["./proto/nictus.proto"], &["./proto"])
        .expect("failed to compile Nictus gateway protocol");
}
