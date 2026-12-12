# Repository Gove
ance & `main` Branch Protection

This document specifies the branch-protection and CI gove
ance baseline for `Teja-ManiKumar/electrophysics-lab`.

## `main` Branch Ruleset Requirements

The default branch (`main`) is protected by a GitHub Repository Ruleset (`main-protection`) enforcing:

1. **History Integrity:**
   - Block branch deletion (`deletion`).
   - Block force-pushes and non-fast-forward rewrites (`non_fast_forward`).
2. **Pull Request & CI Gate Enforcement:**
   - Require pull requests before merging into `main`.
   - Require core verification status checks to pass before merging:
     - `v4 Rust ke
el (ep-core native + wasm32)` (Rust ke
el tests, clippy `-D wa
ings`, WASM build, and Node/WASM parity).
     - `CycloneDX SBOM & npm audit` (SBOM generation + `npm audit --audit-level=moderate`).
     - `RustSec cargo audit` (`Cargo.lock` vulnerability audit).
     - `CI` (root repository verification suite).
3. **Maintainer Break-Glass Bypass:**
   - Repository Administrators (`RepositoryRole` actor ID `5`) hold explicit break-glass bypass permission for emergency hotfixes or release-tag operations. All routine feature and hardening work should pass the required CI checks.

## Local Pre-Push Verification Commands

Before opening or merging a pull request:

```powershell
# Rust ke
el & sparse analog solver checks
cargo test -p ep-circuit
cargo clippy -p ep-circuit --all-targets -- -D wa
ings
cargo check --target wasm32-unknown-unknown -p ep-ke
el-wasm

# Supply-chain SBOM & npm vulnerability checks
node --test tests/wave3b-supply-chain-sbom.test.mjs
cd apps/electrophysics-3d; npm audit --audit-level=moderate; npx tsc --noEmit; npm run build