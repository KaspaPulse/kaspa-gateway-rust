fn main() {
    const SHELL: &str = "../frontend/generated/kgw_frontend_wasm/kgw_frontend_wasm_bg.wasm";
    println!("cargo:rerun-if-changed={SHELL}");
    let wasm = std::fs::read(SHELL).expect("Missing desktop shell WASM. Generate frontend assets before building.");
    assert!(wasm.len() > 8 && wasm.starts_with(b"\0asm\x01\0\0\0"), "Invalid desktop shell WASM");
    // Tauri embeds frontendDist at compile time. Make the frontend directory an
    // explicit Cargo input so generated JS/WASM additions invalidate stale
    // embedded asset maps instead of reusing an executable built before them.
    println!("cargo:rerun-if-changed=../frontend");
    // QA7 release identity must invalidate a previously compiled executable.
    println!("cargo:rerun-if-env-changed=KGW_RELEASE_BUILD");

    let mut attributes = tauri_build::Attributes::new();

    if std::env::var_os("CARGO_FEATURE_E2E_TEST").is_some() {
        println!("cargo:rerun-if-changed=capabilities-e2e");
        attributes = attributes.capabilities_path_pattern("./capabilities*/**/*");
    }

    if let Err(error) = tauri_build::try_build(attributes) {
        println!("{error:#}");
        std::process::exit(1);
    }
}
