# Contributing to Electrophysics Lab

Electrophysics Lab is a **100% standalone desktop and WebAssembly 3D engineering laboratory** for designing, building, modifying, simulating and stress-testing electronics, multi-radix silicon chips (Binary, Ternary, Quaternary Q4, Custom-Radix), CPUs/GPUs/TPUs/SoCs, quantum hardware, and embedded MCU/sensor systems.

## How Work Is Organized (Phase -> Task -> Todo)

Every piece of work follows one strict hierarchy tracked inside [`docs/master-plan/`](docs/master-plan/00_INDEX.md):

1. **Phase** — Major capability milestone (`Phase 0A` through `Phase 10`), ordered by [`04_ROADMAP_MASTER.md`](docs/master-plan/04_ROADMAP_MASTER.md).
2. **Task (Work Package `WP-X.Y`)** — One self-contained deliverable tracked as a row in [`05_ACCEPTANCE_LEDGER.md`](docs/master-plan/05_ACCEPTANCE_LEDGER.md).
3. **Todos (`- [ ]`)** — Exact implementation checklist, file boundaries, interface contracts, failure modes and acceptance gates inside `docs/master-plan/phases/PHASE_*.md`.

## Pick Your Next Task in 2 Minutes

1. Read [`docs/master-plan/01_BUILDER_RULES.md`](docs/master-plan/01_BUILDER_RULES.md) (Laws 1–8).
2. Open [`docs/master-plan/05_ACCEPTANCE_LEDGER.md`](docs/master-plan/05_ACCEPTANCE_LEDGER.md) and find a `NOT_STARTED` work package whose `Depends on` rows are all `VERIFIED`.
3. Click its link into `docs/master-plan/phases/PHASE_*.md` to read the exact files, `[ ]` todos and hard acceptance gates.
4. Create one branch per task (`git checkout -b wp/X.Y-short-name origin/main`).

## Hard Engineering Standards (Summary)

- **100% Standalone (Law 8):** All runtime solvers execute inside our own Rust kernel (`crates/ep-kernel/`, native desktop + `wasm32`) using SHA-256-sealed offline `data/**` vaults. Never add a runtime dependency on external engines or network calls.
- **Open Sandbox Freedom (Law 8):** Users must be able to create, wire, modify, parameterize and invent custom hardware—never ship read-only toys.
- **Zero Stubs & Zero Binary Bloat (Laws 1 & 3):** Never hardcode fake numbers or commit `dist/`, `target/`, `.glb`, `.gltf`, `.hdr` or screenshot files.
- **Scientific Honesty (Law 5):** Keep simulated engineering yield clearly distinct from physical hardware validation (`Level-2: UNQUALIFIED_NO_GO` until authenticated lab measurements exist).
- **Zero CI Failures:** Verify everything locally **before** pushing a PR.

## Required Local Verification Before Opening a PR

```bash
# 1. Master-plan, data vault SHA-256 and full Node regression suite
node --test tests/master-plan-integrity.test.mjs
npm test

# 2. Rust kernel tests, lints, formatting and WebAssembly target
cargo test --workspace --locked
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
cargo check -p ep-kernel-wasm --target wasm32-unknown-unknown

# 3. Phase 30 & Phase 39 clean-tree provenance audits
node scripts/integration-postmerge-phase30.mjs --capture
node scripts/integration-postmerge-phase30.mjs --strict
```

For Phase 07–10 UI/3D work packages, also run the task's Playwright E2E spec, `apps/electrophysics-3d` production build (`npm run build`), and native Tauri WebView2 smoke before marking the ledger row `VERIFIED`.
