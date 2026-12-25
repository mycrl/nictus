fn main() {
    println!("cargo:rerun-if-changed=proto/nictus.proto");

    let mut config = protorpc_build::configure();
    // Prost normally maps `google.protobuf.Empty` to `()`, but protorpc-build
    // expects an identifier. Route it to the internal `proto::Empty` alias.
    config
        .compile_well_known_types()
        .extern_path(".google.protobuf.Empty", "Empty");

    let mut descriptors = config
        .load_fds(&["./proto/nictus.proto"], &["./proto"])
        .expect("failed to load Nictus gateway protocol descriptors");

    // Protorpc's generator shares state across generated descriptors. Leaving
    // the imported descriptor in the request consumes that state before the
    // application package services are emitted.
    descriptors
        .file
        .retain(|file| file.name.as_deref() != Some("google/protobuf/empty.proto"));

    config
        .compile_fds(descriptors)
        .expect("failed to compile Nictus gateway protocol");
}
