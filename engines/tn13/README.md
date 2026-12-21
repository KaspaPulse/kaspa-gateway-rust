# TN13 native qualification

This workspace builds the existing node and bridge sources against Kaspa 2.0.1.
Its lockfile keeps the older WebAssembly bindings separate from Mainline 2.3.0.
The Windows desktop does not yet load this engine. Do not ship this fixture as a worker.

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
