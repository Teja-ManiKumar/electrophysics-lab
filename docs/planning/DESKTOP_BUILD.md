# Desktop build and release (Tauri v2)

The web entry points are unchanged. The Windows desktop shell embeds the Vite
production bundle and exposes the WP-1.1 IPC contract. Release packaging runs
on a Windows machine with WebView2, Rust stable, Git, Node.js, Python 3.11 and
PowerShell 7. CI uses MSVC. A local GNU toolchain works with a space-free
source directory and Cargo target. The artifacts are unsigned.

## Build from the Phase 39 archive

Use a clean checkout with original file bytes. On Windows create it with
Git's autocrlf conversion disabled. Generate the archive from the commit
being released, with its full Git history available.

```powershell
python scripts/phase39-source-baseline.py --build
python scripts/phase39-source-baseline.py --verify
python scripts/phase39-strict-audit.py
./scripts/v4-release/build-desktop-release.ps1 -Repo $PWD.Path -SourceDir C:/ep65-source -TargetDir C:/ep65-target -OutputDir C:/ep65-artifacts
```

For GNU add -Toolchain stable-x86_64-pc-windows-gnu. Source and output
directories must be new and outside the Git checkout. The script authenticates
the exact Phase 39 ZIP against HEAD, its Git tree and the archived source
manifest. It builds from those extracted bytes. The v4.0.0 desktop shell links `ep-kernel` natively while `src-tauri/Cargo.toml`
declares its own standalone `[workspace]`, so the extracted root `Cargo.toml`
remains intact and verified byte-for-byte throughout the build.

The script rebuilds Vite and the app twice with the lockfiles enforced. It
pins executable modification time for bundle inputs and checks every frontend
file and release artifact. The rebuild report records both hashes and any
verified WiX package and product identifiers, loader identifiers and 8.3
alias, compound-file root modification time, and cabinet member timestamps.
All remaining bytes must match after normalizing those fields. Comparison operates on
separate copies and refuses differences outside the documented metadata. It
runs the WP-1.1 desktop smoke and checks WebView2 console errors, reference
vault integrity and Academy availability.

The first build's release archive contains electrophysics-lab.exe,
the NSIS setup executable, the MSI, and the verified release receipt. The GNU
build includes WebView2Loader.dll beside the executable, which loads it at
startup. The release CSP admits the Tauri IPC origin used by WebView2.
[Tauri content security policy](https://v2.tauri.app/security/csp/).
The receipt also records the exact Vite manifest and bundle hashes, Phase 39
archive digest, source commit and tree, and all sealed vault manifest roots.
It records the pinned SKY130 1.95 V SOA, all four Q4 primitives and the physical
scope of the software release. Run the receipt verifier against the exact
source commit and the retained build inputs to check the hashes again.

```powershell
node scripts/v4-release/verify-desktop-release.mjs verify --repo . --baseline benchmarks/evidence/phase39 --artifacts C:/ep65-artifacts/first --frontend C:/ep65-artifacts/first/dist --receipt C:/ep65-artifacts/desktop-release-receipt.json
```

The Windows workflow runs on manual dispatch and v* tags, then uploads the
installers, executable, receipt and rebuild report as Actions artifacts.
The verification ledger may use a later commit to record hashes of an
earlier evidence commit. Putting the archive digest into its own source tree
would change that digest.

## v5.0.0 standalone release (WP-10.4)

Version `5.0.0` ships all six interactive workspaces (`Quantum Lab`, `Silicon CAD`,
`Logic & Custom ICs`, `SoC Architect`, `Board Lab`, and `Reference Library`), the
SHA-256-sealed 9-file reference vault (including the 38-module embedded sensor/actuator
catalog), the standalone RV32IM MCU peripheral bus, and Phase 09 Monte Carlo Build-Success %
stress sweeps with zero external runtime dependencies (Law 8). Verified Windows release
artifacts (`electrophysics-lab.exe`, NSIS setup, MSI, `desktop-release-receipt.json`, and
`desktop-rebuild-comparison.json`) are built twice from the authenticated Phase 39 source
ZIP and staged under `C:/ep-release/`.
