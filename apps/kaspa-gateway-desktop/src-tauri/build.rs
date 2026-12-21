fn main() {
    if std::env::var_os("CARGO_FEATURE_TN13_NATIVE").is_some() {
        use sha2::{Digest, Sha256};
        use std::io::Read;
        assert_eq!(std::env::var("CARGO_CFG_TARGET_OS").unwrap(), "windows", "TN13 worker requires Windows");
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        let dll = out.ancestors().nth(3).unwrap().join("kgw_tn13.dll");
        println!("cargo:rerun-if-changed={}", dll.display());
        let mut file = std::fs::File::open(&dll).expect("Build engines/tn13 kgw-tn13 in the same target directory and profile first");
        let mut hash = Sha256::new();
        let mut bytes = vec![0; 65536];
        loop {
            let n = file.read(&mut bytes).unwrap();
            if n == 0 { break; }
            hash.update(&bytes[..n]);
        }
        let digest: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        println!("cargo:rustc-env=KGW_TN13_SHA256={digest}");
    }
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
