use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("../firmware/stm32f103/Cargo.toml");

    println!("cargo:rerun-if-changed={}", manifest.display());

    let source = std::fs::read_to_string(&manifest).unwrap();

    let version = source
        .lines()
        .map(str::trim)
        .skip_while(|line| *line != "[package]")
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .filter_map(|line| line.split_once('='))
        .find(|(key, _)| key.trim() == "version")
        .map(|(_, value)| value.trim().trim_matches('"'))
        .expect("Firmware version not found");

    println!("cargo:rustc-env=MISTY_FIRMWARE_REQUIRED={version}");

    let firmware = manifest.parent().unwrap();
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let target = out.join("firmware-target");
    let image = out.join("misty-bridge-stm32f103.bin");

    for file in ["src", "Cargo.lock", "memory.x", ".cargo", "flash.sh"] {
        println!("cargo:rerun-if-changed={}", firmware.join(file).display());
    }

    let status = std::process::Command::new(std::env::var_os("CARGO").unwrap())
        .current_dir(firmware)
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("RUSTFLAGS")
        .args([
            "build",
            "--release",
            "--locked",
            "--target",
            "thumbv7m-none-eabi",
            "--target-dir",
        ])
        .arg(&target)
        .status()
        .expect("Firmware build failed");

    assert!(status.success(), "Firmware compilation failed");

    let elf = target.join("thumbv7m-none-eabi/release/misty-bridge-stm32f103");

    let status = std::process::Command::new("bash")
        .current_dir(firmware)
        .args(["flash.sh", "--export"])
        .arg(&image)
        .arg(&elf)
        .status()
        .expect("Firmware export failed");

    assert!(status.success(), "Firmware export failed");

    // Configure experimental widget features before starting the compiler.
    unsafe {
        std::env::set_var(
            "SLINT_ENABLE_EXPERIMENTAL_FEATURES",
            "internal-types,interfaces,shadowable,named-slots,closures,match,testable",
        );
    }

    let root = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("ui/styles");

    let config = slint_build::CompilerConfiguration::new()
        .with_library_paths([("slint-term".into(), PathBuf::from(
            std::env::var_os("DEP_SLINT_TERM_UI_UI").expect("slint-term UI path missing")
        ))].into())
        .with_style("misty".into())
        .with_include_paths(vec![root.join("misty"), root])
        .embed_resources(slint_build::EmbedResourcesKind::EmbedFiles);

    slint_build::compile_with_config("ui/tray.slint", config).unwrap();
}
