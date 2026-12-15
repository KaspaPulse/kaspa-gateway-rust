# Mainnet and RKStratum integration in V66-C3

The Mainnet and TN10 runtime is based on [Rusty Kaspa v2.1.0](https://github.com/kaspanet/rusty-kaspa/releases/tag/v2.1.0) at `01b532e8b553523216471682649693af92f0fd16`. KaspaGateway applies its vendored changes through the workspace Cargo patch table. Keep the official revision tied to the base and the desktop build label tied to the integrated product. TN13 and TN14 retain the revisions and network policies from V66-C2.

## Upstream selection

The comparison covered 19 commits through [the December 11 snapshot](https://github.com/kaspanet/rusty-kaspa/compare/01b532e8b553523216471682649693af92f0fd16...eb30fc43b56c33662c45cd3d1ee69c35fc652690). The resulting changes are limited to the following paths.

| Source | Applied scope |
| --- | --- |
| [#1160](https://github.com/kaspanet/rusty-kaspa/commit/bb738ee0d789344234666e4497864a2086f0f4a2) | Both modified mining files. Track the owner of each spent outpoint and discard the redundant pool index. |
| [#1060](https://github.com/kaspanet/rusty-kaspa/commit/f7d7877363fb97c2ec6871be0e8cbc351d44df10) | The complete bridge subtree delta through the audited head. This includes the atomic counter, worker statistics iteration, tests and tracing. |
| [#1169](https://github.com/kaspanet/rusty-kaspa/commit/5417ed03f4732459cdd594ee0d1bb868c3838bde) | Match chacha20 0.10.2 and its checksum in the vendor test lock. The application lock already included that version. The vendor lock also records the existing gRPC server sha2 dependency. |

The development branch includes separate changes to the UTXO index, RPC surface, consensus internals and SDK. Those changes require their own upgrade and downgrade qualification before use with populated databases.

## Local bridge behavior

KaspaGateway retains its own duplicate submission cache. Local updates address the concern discussed in [#1197](https://github.com/kaspanet/rusty-kaspa/pull/1197), open when reviewed on 2026-12-13. No code from that pull request was imported. Each key uses the worker, pre-PoW hash, parsed job ID and final numeric nonce. A pending duplicate receives the duplicate response. A completed duplicate reuses its recorded outcome without crediting another share. Cache expiry follows insertion order and the entry bound applies on insertion.

## Local verification

Use a separate upstream clone containing the pinned objects. Run the first commands in the gateway root with the same toolchain and native libraries used by the desktop build. Use the packaged vendor workspace for its own tests.

```sh
python e2e/v66_verify_mainnet_backports.py PATH_TO_UPSTREAM_CLONE
cargo build --locked --release -p kaspa-gateway-rk-node --features official-kaspa-runtime-all,rkstratum_cpu_miner --example v66_four_owners
python e2e/v66_mainnet_upgrade.py PREVIOUS_FOUR_OWNERS_EXE CURRENT_FOUR_OWNERS_EXE
python e2e/v66_four_owners.py CURRENT_FOUR_OWNERS_EXE
cd vendor/rusty-kaspa-mainline-hardened
cargo test --locked -p kaspa-mining --lib
cargo test --locked -p kaspa-stratum-bridge --features rkstratum_cpu_miner --lib
cargo test --locked -p kaspa-stratum-bridge --features rkstratum_cpu_miner --bin stratum-bridge
```

Only pass test executables to the upgrade harness. It creates temporary data, starts the C2 fixture and reopens its genesis-only databases twice with the new fixture. It checks RocksDB identities, loopback RPC, Stratum subscriptions and port release. It never sends work or opens a public node. The four-network harness checks simultaneous ownership and clean shutdown separately.
