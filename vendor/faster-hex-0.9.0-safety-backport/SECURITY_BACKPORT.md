# KaspaGateway: faster-hex 0.9.0 compatibility safety backport

Scope: locally vendored **faster-hex 0.9.0** used only to preserve existing semver constraints in Kaspa 2.0.1 Testnet13 and workflow-wasm 0.18.0, while fixing [RUSTSEC-2026-0306](https://rustsec.org/advisories/RUSTSEC-2026-0306.html). This is **not** the upstream 0.10.1 release.

## Exact code change
Relative to the unmodified official 0.9.0 crate source, the only production source edit is in `src/decode.rs`:
- old AVX2 decode loop: `while dst.len() >= 32 {`
- backported 0.10.1 AVX2 decode guard: `while src.len() >= 64 && dst.len() >= 32 {`

The added integration regression `tests/avx2_short_slice_kgw.rs` exercises source lengths shorter than the AVX2 64-byte read; other manifest dependencies remain unchanged. This local source is selected through the root `[patch.crates-io]` entry. Cargo.lock records it as a local path package.

## Verified evidence (10 November 2026, Asia/Riyadh)
- OP612R183B: Windows desktop reverse dependency graph resolves the local patch; package name/version inventory unchanged; `cargo tree --locked --offline` passes.
- OP612R185B: 2 native Rust unit tests pass against the patched source.
- OP612R187B: 4 native Rust tests pass; 42,117 length combinations and 21 round-trip sizes; host AVX2 detected.
- OP612R186: pinned RustSec reports 0 vulnerability findings, **2 unsound warnings** and **14 unmaintained warnings**. The faster-hex advisory remains by **version**, because this is a local 0.9.0 backport. Do **not** suppress or count the warning as globally closed.

## Release gate (not yet cleared)
- Independently inspect the local diff against the official 0.10.1 fix and retain its exact hash.
- Rebuild the complete Windows Tauri test candidate and rerun GUI, IPC, Explorer and Node/Bridge native tests affected by the dependency change.
- Assess WebView2 allocation *before* the Tauri 40 MiB raw-message pre-JSON check. This patch does **not** close that transport risk.
- Linux's `glib 0.18.5` warning is separate; Linux release remains HOLD.
- Independent penetration/security assessment and packaging review remain pending.

No GitHub Actions, paid CI, scheduled tasks, production deployment or Mainnet process changes are allowed by this remediation. Do not delete the original source before a verified newer-compatible dependency replacement is ready.
