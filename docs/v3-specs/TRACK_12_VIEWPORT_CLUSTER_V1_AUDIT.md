# Track 12 Spec — High-Scale 3D Viewport, Cluster CLI & Version 1.0 Release Readiness (`V3-097` – `V3-100`)

**Wave:** Wave 4 | **Primary Folders:** `apps/electrophysics-3d/src/engine/`, `apps/electrophysics-3d/src/ui/`, `crates/ep-kernel/src/bin/ep-kernel-cli.rs`, `apps/electrophysics-3d/src-tauri/`
**Reference Benchmark Domain:** High-scale CAD 3D instanced rendering, headless cluster engineering automation, epistemic UX transparency, and cross-platform desktop release engineering.

---

## TODO V3-097 — High-Scale 100k+ Polygon 3D/WebGPU Viewport & Live Multiphysics Field Shaders

* **Target Folders/Files:** `apps/electrophysics-3d/src/engine/renderer.ts`, `apps/electrophysics-3d/src/engine/graphicsPresets.mjs`, `apps/electrophysics-3d/src/engine/qualityGovernorPolicy.mjs`, `apps/electrophysics-3d/src/physics/thermalVisuals.ts`, `apps/electrophysics-3d/src/engine/instancedCadMesh.ts` *(new)*.
* **Governing Graphics & Two-Knob Scaling Architecture:**
  * Replace per-polygon individual draw calls with **GPU instanced buffers** (`InstancedMesh` / BVH frustum culling + hierarchical spatial LOD) so 100,000+ silicon mask polygons, 16-layer PCB trace/via arrays, and 50+ qubit cryo-QPU rigs render smoothly under `< 200` draw calls.
  * Live custom **GLSL/WGSL volumetric & surface field shaders** driven directly by `EPWF` binary solver frames: 3D thermal heatmaps (Perceptually Uniform Inferno/Turbo colormap with physical Kelvin legend), electric/magnetic $|\mathbf{E}|, |\mathbf{H}|$ vector streamlines, PDN current-density / IR-drop overlays, and animated fault beacons.
  * Strict Two-Knob separation: Graphics Quality Tier (`Ultra/High/Medium/Low` + FPS hysteresis governor) scales visual detail/LOD cleanly on weak laptops without ever altering underlying physics math or solver accuracy.
* **Hard Invariants:**
  * Zero draw-call blowup (`drawCalls <= 250` on a 100,000-polygon silicon/PCB test scene); colorbars display exact physical SI min/max bounds matching solver output.
* **Quantitative Acceptance Oracles:**
  * Automated rendering benchmark verifying 100,000-polygon geometry ingestion, instanced draw-call cap, and live shader uniform binding without WebGL/WebGPU errors in Playwright Chromium.

---

## TODO V3-098 — Headless Cluster Batch Runner, Scriptable Project API & Signoff Dossier Generator

* **Target Folders/Files:** `crates/ep-kernel/src/bin/ep-kernel-cli.rs`, `crates/ep-kernel/src/batch_runner.rs`, `crates/ep-kernel/src/dossier.rs` *(new)*.
* **Governing Automation & Dossier Contract:**
  * Parallel multi-core batch runner in `ep-kernel-cli` supporting parameter sweeps, corner matrices, checkpoint/resume (`V3-005`), and deterministic NDJSON/CSV streaming for cluster/CI jobs.
  * **Engineering Signoff Dossier Generator (`--dossier <DIR>`):** Compiles a self-contained, SHA-256-sealed report (`dossier.json`, `dossier.md`, `dossier.html`, `MANIFEST.sha256`) bundling:
    * Exact commit SHA, solver versions, `ExecutionProfile`, and input file hashes.
    * Per-domain pass/fail tables, `PhysicsBuildSuccessReport` with Wilson 95% CIs, Sobol top sensitivity drivers, DRC/LVS/STA/SI-PI/QEC summaries, and explicit `ValidationTier` + `unmodeledRisks`.
* **Hard Invariants:**
  * Every number inside the generated HTML/Markdown dossier is derived directly from canonical `dossier.json` (zero hand-written summary text, zero mismatched numbers).
* **Quantitative Acceptance Oracles:**
  * Generates and hash-verifies complete signoff dossiers for all 10 Track 11 reference gallery inventions via `ep-kernel-cli`.

---

## TODO V3-099 — Interactive Physics-Assumption Transparency Cards & Guided Invention Workflows

* **Target Folders/Files:** `apps/electrophysics-3d/src/ui/cad/PhysicsTransparencyCard.tsx` *(new)*, `apps/electrophysics-3d/src/ui/InspectorPanels.tsx`, `apps/electrophysics-3d/src/ui/academy/AcademyDrawer.tsx`.
* **Governing Epistemic UX Contract:**
  * Every studio panel (`Silicon`, `Logic`, `SoC`, `Board`, `Quantum`, `Multiphysics`) surfaces a live, collapsible **Physics & Verification Card** displaying:
    * Exact active governing equations & model order (e.g., *Analytical BSIM4 + Ward–Dutton Charge*, *Nedelec 3D Curl-Curl FEM*, *Sparse Blossom d=17*).
    * Verified operating envelope & active `ExecutionProfile` (highlighting immediately if any node/device approaches envelope bounds).
    * Clear **"Verified vs. Model-Predicted vs. Unmodeled"** status pill (`MODEL_PREDICTED_PRE_HARDWARE` vs. `HARDWARE_CALIBRATED` vs. `PHYSICALLY_QUALIFIED`) and one-click link to exact governing spec and held-out calibration residuals.
  * Guided interactive *"Invent -> Simulate -> Stress -> Export"* checklists inside `AcademyDrawer` using freeform user edits rather than read-only demos.
* **Hard Invariants:**
  * No studio may display a Build Success % without visibly rendering its `ValidationTier`, sample size $n$, Wilson 95% CI, and unmodeled-risk count in the same viewport panel.
* **Quantitative Acceptance Oracles:**
  * Playwright E2E verifies the transparency card renders accurate live solver provenance, `ValidationTier`, and unmodeled-risk disclosures across all 6 labs.

---

## TODO V3-100 — Sovereign Version 1.0 Release Audit & Cross-Platform Desktop Packaging

* **Target Folders/Files:** `.github/workflows/v4-desktop-release.yml`, `apps/electrophysics-3d/src-tauri/`, `docs/VERIFICATION_STATUS.md`, `docs/MASTER_PLAN_V3.md`, `README.md`.
* **Governing Release Signoff Gate:**
  * Complete end-to-end audit before tagging `v1.0.0`:
    1. `99/99` prior V3 TODOs checked `- [x]` and verified green on `origin/main`.
    2. Zero Clippy warnings (`-D warnings`), clean `cargo fmt --check`, clean `cargo test --workspace --locked` on Linux, Windows, and macOS.
    3. Validated `ep_kernel_wasm.wasm` + zero-skip WASM tests + strict TypeScript + Vite build + full Playwright E2E suite.
    4. Cross-platform native desktop installer bundles (Windows `.msi`/`.exe`, Linux `.AppImage`/`.deb`, macOS `.dmg`) built, smoke-tested, and SHA-256 checksummed.
    5. All 10 Track 11 real-scale reference gallery inventions + all public-measurement calibration scorecards + all Lean 4 formal proofs passing 100%.
    6. Explicit, prominent Tier 4 physical-build gate preserved: software Version 1.0 delivers maximum computational fidelity and public-benchmark calibration while honestly gating unmeasured physical fabrication signoff until independent lab measurements are ingested.
* **Quantitative Acceptance Oracles:**
  * 100% green GitHub Actions across every workflow, reproducible desktop installer smoke tests passing, and zero broken links or unverified claims anywhere in docs or UI.