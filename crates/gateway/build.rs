fn main() {
    println!("cargo:rerun-if-changed=proto/gateway.proto");

    let mut config = protorpc_build::configure();
    // Prost normally maps `google.protobuf.Empty` to `()`, but protorpc-build
    // expects an identifier. Route it to the internal `proto::Empty` alias.
    config
        .compile_well_known_types()
        .extern_path(".google.protobuf.Empty", "Empty")
        .type_attribute(
            ".nictus.gateway.OpenSessionRequest",
            "#[derive(serde::Serialize, serde::Deserialize)] #[serde(rename_all = \"camelCase\")]",
        )
        .type_attribute(
            ".nictus.gateway.Resolution",
            "#[derive(serde::Serialize, serde::Deserialize)]",
        )
        .type_attribute(
            ".nictus.gateway.IceServer",
            "#[derive(serde::Serialize, serde::Deserialize)] #[serde(rename_all = \"camelCase\")]",
        )
        .type_attribute(
            ".nictus.gateway.OpenSessionResponse",
            "#[derive(serde::Serialize, serde::Deserialize)] #[serde(rename_all = \"camelCase\")]",
        );

    let mut descriptors = config
        .load_fds(&["./proto/gateway.proto"], &["./proto"])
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
