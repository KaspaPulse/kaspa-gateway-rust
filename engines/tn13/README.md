# TN13 native qualification

This workspace builds the existing node and bridge sources against Kaspa 2.0.1.
Its lockfile keeps the older WebAssembly bindings separate from Mainline 2.3.0.
The Windows desktop loads kgw_tn13.dll inside its supervised worker. It checks
the DLL against the SHA-256 digest recorded at build time before loading it.
Use one dedicated target directory and the same profile for both commands.
Run these from the repository root after generating the desktop frontend assets.

```powershell
$env:CARGO_TARGET_DIR = Join-Path $PWD "target"
cargo build --locked --manifest-path engines/tn13/Cargo.toml -p kgw-tn13
if ($LASTEXITCODE -ne 0) { throw "TN13 build failed" }
cargo build --locked -p kaspa-gateway-desktop --bin kaspa-gateway-desktop --features official-kaspa-runtime-all
if ($LASTEXITCODE -ne 0) { throw "Desktop build failed" }
```

Deploy the resulting EXE and DLL together in the same directory. Rebuild the
desktop after replacing the library. A missing or changed DLL prevents TN13
startup. The normal desktop build without the TN13 feature needs no DLL.
The tests below use an isolated local network. Do not ship the test fixture.

From the repository root with the native build prerequisites installed, run

```sh
cargo build --locked --manifest-path engines/tn13/Cargo.toml --example v66_tn13_upgrade
cargo test --locked --manifest-path engines/tn13/Cargo.toml --lib
```

Use an empty, absolute test directory named v66-loopback-<unique> for KGW_V66_TEST_ROOT.
Set KGW_V66_ISOLATED_QA to TN13_PAIR_NO_MINING for the test processes only.
Run seed then peer, waiting for each ready file. Run observe and guards.
Write a stop file under peer and then seed, and verify both processes close.
The test uses loopback peers. It does not establish public synchronization.
