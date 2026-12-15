# Kaspa Gateway

Kaspa Gateway is a local-first Rust/Tauri desktop control plane for the official Kaspa node and Stratum bridge runtimes. It owns configuration, process lifecycle, status, observability, local data workflows, and desktop orchestration; it does **not** replace Kaspa consensus, `kaspad`, or the bridge runtime.

## Source distribution

This repository contains the desktop sources. It does not distribute an installer, a precompiled application or a production release. The security review for an integrated node build remains open. See [the upstream consensus compatibility decision](https://github.com/kaspanet/rusty-kaspa/pull/1176).

GitHub workflows and Dependabot configuration are excluded. Build and test locally. The desktop uses the pinned Rust toolchain and generated frontend assets. After installing the build prerequisites, regenerate the WebAssembly module and the template adapters from the project root.

```sh
cargo run --locked -p xtask --bin xtask -- frontend-wasm-codegen write
cargo run --locked -p xtask --bin xtask -- frontend-template-codegen write
```

The Wry custom protocol example is supplied as WebAssembly text source. The DuckDB archive contains native sources used during compilation. Compressed test data remains under the vendored test directories.

## Networks

- **mainnet** — stable
- **testnet10** — stable supported testnet
- **testnet13** — experimental, explicit opt-in

See [docs/USER_GUIDE.md](docs/USER_GUIDE.md) for the current runtime, port, configuration, and user workflow details.

## Architecture

The workspace uses Rust 2024 edition with canonical build/release toolchain Rust 1.99.1 and MSRV Rust 1.97.1.

Major ownership surfaces include:

- Rust/Tauri desktop backend
- Rust runtime/process ownership and lifecycle
- Rust node and bridge integration
- Rust/WASM frontend implementation
- Rust/WASM E2E implementation
- Rust-owned CI/release orchestration through `xtask`
- deterministic generated WebView and test adapters
- pinned, declarative GitHub Actions adapters

Architecture and runtime contracts are documented in [docs/architecture/README.md](docs/architecture/README.md).

## Build and verify from source

Prerequisites vary by platform. The repository CI is the authoritative build/qualification contract.

Basic Rust verification:

```bash
cargo check --locked --workspace --all-targets
cargo test --locked --workspace
cargo run --locked -p xtask -- language-policy strict
```

Frontend/E2E generated-contract verification requires the pinned WASM toolchain used by CI, including `wasm-pack 0.15.0` and the `wasm32-unknown-unknown` Rust target.

Desktop npm dependencies are lockfile-managed under `apps/kaspa-gateway-desktop/`; E2E dependencies are lockfile-managed under `e2e/`.

## Security and supply chain

The repository uses, among other controls:

- Rust formatting, locked compilation, tests, and Clippy with warnings denied
- RustSec auditing, `cargo deny`, and unused-dependency analysis
- npm audit and project-specific dependency policy gates
- GitHub dependency review
- CodeQL for Rust
- TruffleHog secret scanning
- ClusterFuzzLite
- pinned GitHub Actions SHAs
- workflow contract validation
- deterministic generated-code checks
- release checksums, SBOMs, and provenance attestations

See [SECURITY.md](SECURITY.md) and [docs/security/SECURITY_BASELINE.md](docs/security/SECURITY_BASELINE.md).

## Documentation

- [User Guide](docs/USER_GUIDE.md)
- [External Interfaces](docs/EXTERNAL_INTERFACES.md)
- [Architecture](docs/architecture/README.md)
- [Security Baseline](docs/security/SECURITY_BASELINE.md)
- [Desktop Release Runbook](docs/runbooks/desktop-release.md)
- [Contributing](CONTRIBUTING.md)

## Repository hygiene

Generated build directories, local validation artifacts, and derived WASM binaries are intentionally excluded from source control. Product/release artifacts are produced by CI from exact source commits rather than committed as binary source artifacts.

## License

Licensed under either of:

- Apache License 2.0 — see [LICENSE-APACHE](LICENSE-APACHE)
- MIT License — see [LICENSE-MIT](LICENSE-MIT)
