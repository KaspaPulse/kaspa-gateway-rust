# Dependency Risk Register

## Current Classification

**2026-12-13 release status: HOLD.** The independently verified critical RISC Zero advisory GHSA-g6qg-9j8p-7j87 remains blocking because the native STARK circuit is retained for consensus compatibility. See SECURITY_ADVISORIES.md and upstream Rusty Kaspa PR #1176. Historical RustSec and npm scanner results below are not a current release clearance; residual findings remain visible.

Current npm classification (verified 2026-12-14, revisions d221a1d and f25d68d):

- Desktop lockfile: 0 npm audit vulnerability nodes (all severities).
- E2E lockfile: 0 Critical, 0 High, 21 Moderate, 0 Low; these are dependency graph nodes, not 21 distinct CVEs.
- V72-A3 eliminated the Critical/High audit nodes by updating cross-spawn 7.0.6 to 7.1.2, ws 8.21.3 to 8.23.2 and fast-xml-parser 5.10.1 to 5.12.1. No package manifest or security-policy pin was changed.
- Remaining direct advisory roots are css-what, glob and minimatch. npm proposes a WebdriverIO 10.2.0 major migration; current Tauri service 1.5.1 declares peer webdriverio ^9.0.0. Do not force incompatible peer dependencies or blanket overrides.
- E2E deprecation exceptions remain exact and expire 2027-01-31 under the current machine-readable policy; no vulnerability exception was added. The policy remains fail-closed for the Moderate findings.
- Evidence: local AI build-env/logs/v72-staged-npm-desktop-verify.json, v72-a4-e2e-audit.json; no comprehensive Rust or production security clearance.

Known Rust warning classes:

- unmaintained transitive dependencies
- unsoundness advisories in transitive dependencies
- deprecated GTK3-related bindings
- discontinued async ecosystem packages
- older serialization dependencies

## Policy

Warnings are not treated as immediate release blockers merely because they are transitive or deprecated. Confirmed Critical/High/Moderate npm vulnerabilities are blocking. Low npm findings may be accepted only by exact advisory/path/version contract with an expiry; any new or drifting npm warning fails closed. Rust findings retain their documented reachability/upstream review policy.

They must remain visible and reviewed when:

- Rusty Kaspa bindings are updated
- Tauri dependencies are updated
- Cargo.lock changes
- Release assets are rebuilt

## Required Review Questions

For every warning:

1. Is the crate direct or transitive?
2. Is the affected API reachable from KGW?
3. Is there an upstream update?
4. Is the warning inherited from Rusty Kaspa, Tauri, or KGW?
5. Is a documented exception still justified?

## Current Action

The E2E Moderate findings and critical RISC Zero consensus-verifier hold block release. Review supported upstream migration paths; retain the current machine-readable policy unchanged and keep all findings visible. Do not broaden exceptions merely to keep CI green.

## Historical managed npm exceptions - 2026-09-11 (superseded by current classification)

The E2E tree has zero Critical, High, or Moderate npm audit findings after updating the supported WebdriverIO 9.31 line to exact 9.31.7 pins and resolving `js-yaml` to 4.3.2.

Temporary upstream-only exceptions are machine-controlled in `docs/security/npm-dependency-policy.json` through **2026-10-10**:

- Low GHSA-73rr-hh4g-fpgx through `@wdio/mocha-framework` 9.31.7 -> Mocha 11.8.0 -> `diff` 7.0.0.
- Deprecated `glob` 10.5.0 in supported WebdriverIO/config paths.
- Deprecated `whatwg-encoding` 3.1.1 through current Cheerio/encoding-sniffer.

The Rust `xtask` command `npm-dependency-policy-gate` fails blocking CI on any new finding, severity/advisory/path/lock drift, deprecation-set drift, stale exception, or review-window expiry. Broad ignores and unsupported major overrides are prohibited. Durable evidence and the removal condition are tracked as `SEC-0002`.

Fresh 2026-09-11 registry verification found no supported compatible removal path. Latest WebdriverIO remains 9.31.7 and `@wdio/mocha-framework` still constrains Mocha to `^11.8.0`; the non-vulnerable current Mocha/diff lines are Mocha 12.0.0 / diff 9.0.0 outside that supported contract. Latest `@wdio/config` remains on the glob 10 line, and Cheerio 1.2.0 still retains the encoding-sniffer path that resolves `whatwg-encoding` 3.1.1. The **2026-10-10** review deadline is unchanged; no exception was widened or extended.
