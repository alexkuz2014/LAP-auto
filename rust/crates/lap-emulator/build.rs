fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=proto/emulator_controller.proto");
    std::env::set_var("PROTOC", protoc_bin_vendored::protoc_bin_path()?);
    tonic_build::configure()
        .build_server(true)
        .server_mod_attribute("android.emulation.control", "#[cfg(test)]")
        .compile_protos(&["proto/emulator_controller.proto"], &["proto"])?;
    Ok(())
}
