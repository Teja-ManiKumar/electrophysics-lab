# Security Policy

## Supported Versions

Security updates and supply-chain vulnerability remediations are applied to the `main` branch of `electrophysics-lab`.

## Reporting a Vulnerability

Please report security vulnerabilities privately via GitHub Security Advisories (`Security` -> `Report a vulnerability` on this repository) rather than opening a public issue. Include:

- Affected component (`ep-kernel` crate, `electrophysics-3d` UI, Tauri desktop shell, or `.eplab` container seal).
- Minimal reproduction steps or proof-of-concept payload.
- Impact assessment (e.g., seal bypass, arbitrary file/IPC execution, dependency CVE).

## Automated Supply-Chain Verification

Every push to `main`, every pull request targeting `main`, and a weekly scheduled run execute `.github/workflows/supply-chain-security.yml`:

1. **RustSec Audit (`cargo-audit`):** Audits both root `Cargo.lock` (`ep-kernel` / `ep-kernel-wasm`) and `apps/electrophysics-3d/src-tauri/Cargo.lock` against the RustSec Advisory Database.
2. **npm Audit (`npm audit --audit-level=moderate`):** Audits `apps/electrophysics-3d/package-lock.json` fail-closed on moderate, high, or critical advisories.
3. **CycloneDX 1.5 SBOM Generation:** Produces and hashes `sbom-rust-kernel.cdx.json`, `sbom-rust-tauri.cdx.json`, `sbom-web-app.cdx.json`, `sbom-combined.cdx.json`, and `sbom-manifest.sha256.json` via `scripts/security/generate-cyclonedx-sbom.mjs`.