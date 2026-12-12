use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").unwrap()
    ).join("../firmware/stm32f103/Cargo.toml");

    println!("cargo:rerun-if-changed={}", manifest.display());

    let source = std::fs::read_to_string(&manifest).unwrap();

    let version = source.lines()
        .map(str::trim)
        .skip_while(|line| *line != "[package]")
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .filter_map(|line| line.split_once('='))
        .find(|(key, _)| key.trim() == "version")
        .map(|(_, value)| value.trim().trim_matches('"'))
        .expect("Firmware version not found");

    println!("cargo:rustc-env=MISTY_FIRMWARE_REQUIRED={version}");

    // Configure experimental widget features before starting the compiler.
    unsafe {
        std::env::set_var(
            "SLINT_ENABLE_EXPERIMENTAL_FEATURES",
            "internal-types,interfaces,shadowable,named-slots,closures,match,testable",
        );
    }

    let root = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").unwrap()
    ).join("ui/styles");

    let config = slint_build::CompilerConfiguration::new()
        .with_style("misty".into())
        .with_include_paths(vec![root.join("misty"), root])
        .embed_resources(slint_build::EmbedResourcesKind::EmbedFiles);

    slint_build::compile_with_config("ui/tray.slint", config).unwrap();
}
