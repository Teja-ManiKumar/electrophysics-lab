# Verification status — Phase 0 audit ledger

## Phase 0 merged-stage ledger (software only)

All **96 research-software phase source trees (Stages A–Q)** are integrated on `main`. This is a source/software milestone, **not** complete physical validation, a production authorization or proof that every aspirational feature is implemented.

| Stage | Phases | Merged PR | Exact merge commit on `main` |
| --- | --- | --- | --- |
| M | 73–77 | [#94](https://github.com/god88844-hub/invention-lab/pull/94) | [`5c7215b2372b5647f094f9e822dcf5409b091411`](https://github.com/god88844-hub/invention-lab/commit/5c7215b2372b5647f094f9e822dcf5409b091411) |
| N | 78–83 | [#90](https://github.com/god88844-hub/invention-lab/pull/90) | [`e5d258318063e14e0995c93451dfaaa93fbf45b5`](https://github.com/god88844-hub/invention-lab/commit/e5d258318063e14e0995c93451dfaaa93fbf45b5) |
| O | 84–88 | [#91](https://github.com/god88844-hub/invention-lab/pull/91) | [`6cf6167d6c5be86e96dfd97f77921cf8243558b9`](https://github.com/god88844-hub/invention-lab/commit/6cf6167d6c5be86e96dfd97f77921cf8243558b9) |
| P | 89–92 | [#92](https://github.com/god88844-hub/invention-lab/pull/92) | [`1979781e29073a6e6c6c762e859eede03db56fe5`](https://github.com/god88844-hub/invention-lab/commit/1979781e29073a6e6c6c762e859eede03db56fe5) |
| Q | 93–96 | [#93](https://github.com/god88844-hub/invention-lab/pull/93) | [`adcb4299eeb184940b286dadb1b3bc351e82b092`](https://github.com/god88844-hub/invention-lab/commit/adcb4299eeb184940b286dadb1b3bc351e82b092) |

| Verified in scoped research software / authentic primitive-cell flow | Still open or explicitly NO-GO |
| --- | --- |
| Stage M's four Q4 primitive cells have native Magic **DRC=0**, unique root-level Netgen terminal LVS with exact pins and RC PEX evidence. | **0/6 complete physical ALUs** independently pass top-level DRC/LVS/PEX; a passed primitive is not a passed ALU. |
| Source-pinned SKY130/open_pdks provenance and SHA-256 auditing; strict **1.95 V** SKY130 core four-terminal SOA guard. | No active authenticated process/mismatch statistical expressions in the audited model; the genuine **4,000 primitive + 2,400 ALU** trial campaign has **not** been performed. Level-1 `INSUFFICIENT_MODEL_DATA`, yield `UNKNOWN`. |
| Stages N–Q provide bounded 3D, AI Co-Inventor, invented ISA/TPU/QPU references, and optional FPGA/instrument/GDS intake, with fail-closed software tests. | Stage O yield is **synthetic**, not silicon yield. No independently calibrated physical holdout, authenticated full ALU silicon, trusted reviewer authorization, or fabrication signoff. Level-2 `UNQUALIFIED_NO_GO`. |

Review exact-commit [GitHub Actions](https://github.com/god88844-hub/invention-lab/actions), [verification](https://github.com/god88844-hub/invention-lab/blob/main/docs/VERIFICATION_STATUS.md) and [roadmap](https://github.com/god88844-hub/invention-lab/blob/main/ROADMAP.md) before drawing any conclusion from a green software check.


A green **software** check never establishes measured silicon performance. Examine the exact commit and artifact, not the headline verdict.

## Authentic native evidence

| Run | Verified finding | Source |
| --- | --- | --- |
| [44533413910](https://github.com/god88844-hub/invention-lab/actions/runs/44533413910) | Q4 primitive Magic DRC 0, Netgen terminal LVS unique, RC PEX | Native job artifact |
| [44536314808](https://github.com/god88844-hub/invention-lab/actions/runs/44536314808) | Processed PDK file hash validated; missing combined MC model | Real processed library |
| [44548482333](https://github.com/god88844-hub/invention-lab/actions/runs/44548482333) | 783 installed SPICE files, 150 reachable includes; zero active statistical expressions | Source-bounded transitive audit |

| Primitive | Exact top-level pins | Native DRC / LVS / PEX |
| --- | ---: | --- |
| q4_thresh_det | 6/6 | PASS native physical-cell rules |
| q4_inv | 6/6 | PASS native physical-cell rules |
| q4_mux4 | 8/8 | PASS native physical-cell rules |
| q4_half_adder | 8/8 | PASS native physical-cell rules |

**Scope:** These are four primitive cell native geometries; **0/6 hierarchical ALUs** have independent top-level physical DRC/LVS/PEX verification. No genuine 6,400-trial statistical campaign has completed on the pinned model.

## Exact pinned SHA-256 / source provenance

| Evidence | Source identity |
| --- | --- |
| Original SkyWater sky130_fd_pr source | `f62031a1be9aefe902d6d54cddd6f59b57627436` |
| open_pdks source | `0c1f82326278a0871f0a1fc4bdacf94c88e78e4d` |
| Processed sky130.lib.spice | `4fcb2a538312de6f71c718c6be325fe865d5c4248a76dd5f7d2e8512df0d54ef` |
| Transitive audit JSON, run 44548482333 | `89014e4f6936a1e340eebc5059019fc956e95d78f9f34a9a323972b4fd850123` |
| ZIP artifact run 44548482333 | `4895669cee21f56bdbcb5ad1d88569344c223594c8673e936e095e3b0ddf84bb` |
| Source manifest run 44548482333 | `025ec0441a055d39f7191e6d2218b6f23a81012456e5d71e9127eed0c1f38f41` |

Per-cell PEX digest evidence: [Stage M forensic source JSON](../benchmarks/evidence/stage-m-44548482333-fail-closed-forensics.json). The [Phase 0 software acceptance script](../scripts/stage-m-phase0-acceptance.py) compares each actual file and refuses fabricated yield or altered model bytes.

## Never bypass

- SKY130 1.8 V core four-terminal **pairwise SOA <= 1.95 V**, validated from genuine waveforms before claiming it passes.
- Original PDK source commit and every source/model file SHA-256; selected statistical corner must contain authentic active process+mismatch switches and real seeded variation.
- Magic zero-error physical DRC, Netgen top-level unique terminal LVS with exact complete external pin set and order, SHA-bound PEX. Never accept a matching nested subcell as top-level LVS.
- **Absent statistical input = Level-1 INSUFFICIENT_MODEL_DATA**, yield UNKNOWN, Wilson interval UNKNOWN. Phase 0 expected-fail-closed can PASS as a software *gate test*; it cannot be VIRTUALLY_QUALIFIED.
- **Level-2 UNQUALIFIED_NO_GO** until independently authenticated physical measurement and reviewer trust. No CI/self-signed bypass.

## Honest capabilities

| Workstream | Software/research state | Physical boundary |
| --- | --- | --- |
| N Workbench | 3D scene/interaction and bounded automated checks | No full physical CAD signoff |
| O Co-Inventor | Approval-gated and synthetic/model-based optimization | Not wafer-calibrated yield |
| P virtual ISA / TPU / quantum | Source-bounded interpreter, ONNX and idealized feedback | No full Linux boot, measured TPU or live quantum |
| Q hardware bridge | Candidate FPGA/SCPI/trace/GDS workflows | No physical signoff or wafer authorization |

See [ROADMAP](../ROADMAP.md) and [continuation guide](CONTINUATION_GUIDE.md). Verify current main GitHub CI for any later merge or release.
---

## v2 Electrophysics Lab — verification frontier (M4–M7)

**Test totals (exact, verified 2026-11-20 on `feature/v2-electrophysics-lab`)**

| Suite | Result |
| --- | --- |
| `npm test` (Phase 0 + reference library + physics-engine + quantum-engine) | **1036 pass / 0 fail / 1 skip** |
| — of which Phase 0 legacy stages | 1007 pass / 0 fail / 1 skip (baseline preserved) |
| — `tests/physics-engine.test.mjs` (M5) | 15 pass |
| — `tests/quantum-engine.test.mjs` (M6) | 14 pass |
| `npm run test:e2e` (headless Chromium smoke, apps/electrophysics-3d) | **4 pass / 0 fail** |
| `vite build` (3D app incl. physics + quantum workers) | clean |

**Verified deliverables**

- 5 bays live (quantum cryo + photonic + tweezer modes; SKY130A stack with layer-peel
  microscope and 4 verified Q4 primitives; unified-memory SoC composer; forensics vault;
  offline library with in-browser SHA-256 verification, 6/6 ✓).
- Real-time physics: MNA (Shichman–Hodges + CLM, numeric Jacobian, source stepping),
  2D FTCS heat PDE, cryo ODE — 240 Hz in a Web Worker; electro-thermal R(T) coupling.
- Failure physics at exact verified thresholds: gate-oxide TDDB trip at Vgs > 1.95 V
  (E-model, γ ≈ 300 dec/V), Cu fusing 1085 °C, FR-4 delamination 260 °C, cryo quench
  > 12 mW — each with arc/char/smoke/quench FX and a 100 ms forensic autopsy
  (oscilloscope, slow-motion scrubber, JSON/Markdown export, physics-valid AI fix).
- Noisy quantum simulation: Lindblad density-matrix solver (trace-preserving,
  Cholesky-positivity-checked, analytic T1/T2 agreement), three modalities on one QHAL,
  Pauli-frame QEC with quadratic logical-error suppression, fixed-seed reproducible
  AI Co-Inventor optimizer with SHA-256-sealed bundle export.

**Boundary (unchanged)**: everything above is simulation evidence. No physical
validation claims are made or unlocked; the Phase 3 measurement gates (G1–G7) remain
the only path to `physicalValidation`, and no real-measurement dataset exists in this
repository. Level-1 `INSUFFICIENT_MODEL_DATA` / Level-2 `UNQUALIFIED_NO_GO` discipline
applies to all hardware claims.

## v2.1 (M8–M10) verification update

| Suite | Result |
| --- | --- |
| `npm test` (incl. panel-close 4, sandbox-netlist 7, chip-engine 7) | **1054 pass / 0 fail / 1 skip** |
| Playwright: v2 smoke (M7) + close-UX (M8, incl. Phase 0 legacy panels via serve.mjs harness) | 7 pass / 0 fail |

New engines are simulation models and carry their badges: the SoC
architecture comparison is `SIMULATED_ARCHITECTURAL_MODEL`; failure physics
still cite 06_failure_physics_thresholds.json exactly (1.95 V / 1085 °C /
260 °C / 12 mW); no physical-validation claims anywhere.

## v3 (M11–M14) verification update

| Suite | Result |
| --- | --- |
| `npm test` | **1054 pass / 0 fail / 1 skip** (unchanged — v3 is UI/interaction layer; engines untouched) |
| Playwright (v3 shell 4 + legacy close-UX 1) | **5 pass / 0 fail** (serial + 1 retry) |
| Phase 30 integration audit (local) | CAPTURE + STRICT PASS |
| Phase 39 reproducible source baseline (local) | SELF-TEST / BUILD / VERIFY / STRICT-AUDIT PASS |

M11 root cause: test-generated artifacts (evidence tarballs, dist/) were
tracked, so `npm test` dirtied the tracked tree and the Phase 30/39
`git diff HEAD` audits failed. Untracked + gitignored — no gate weakened.
Local Windows verification additionally required `core.autocrlf=false`
(byte-exact Git-original comparison); CI Linux runners are unaffected.

Evidence boundary unchanged: the SoC architecture comparison remains
`SIMULATED_ARCHITECTURAL_MODEL`; all failure physics cite
06_failure_physics_thresholds.json exactly; no physical-validation claims.

---

## v11 / Track 10 verification status (Waves 1–10F)

**Updated:** 2026-12-16 on `main` (`apps/electrophysics-3d` v11.0.0, Rust `ep-kernel` workspace + `ep_kernel_wasm.wasm`).

### Rust Kernel & WASM Architecture (`crates/ep-kernel`)

| Crate | Scope | Verification |
| --- | --- | --- |
| `ep-core` | Admission budgets, SHA-256 reference vault, Wilson CI yield report, zero-dependency ELF32 + DWARF v2–v5 parser | `cargo test --workspace`, Lean 4 conformance |
| `ep-circuit` | Sparse KLU-style MNA (1,000+ nodes), BSIM4 short-channel MOSFET, Bank-Coughran adaptive LTE TR-BDF2 `.TRAN`, `.SUBCKT PARAMS:`, `.NOISE`, `.FOUR`/FFT, `.STEP PARAM` | Track 6A & Track 10B live `ngspice` differential CI |
| `ep-em` | Sparse 2D/3D Finite-Volume Laplace-Poisson EM solver, quasi-TEM PCB/CPW RLGC, 3D transmon Maxwell matrix | Track 10A live SciPy `spsolve` differential CI |
| `ep-pcb` | 2D boolean copper pours (`filled_polygons` slabs, 4-spoke thermals, dead-copper pruning), multi-layer octilinear A* + PathFinder router, SI/PI S-parameters, ISO-10303-21 STEP & KiCad 8 `.kicad_pcb`/`.kicad_sch` round-trip | Track 6C & Track 10D live KiCad 8 `kicad-cli` DRC=0 CI |
| `ep-chip` | RV32IM + custom ISA/pipeline/floorplan, SKY130A hierarchical multi-row cell compiler (Met1–Met4, SPEF RC, GDSII), native RV32IM ELF32+DWARF debugger with cycle-accurate DMA/Timer/IRQ/UART/SPI/I2C co-sim | Track 6B & Track 10C live KLayout DRC/LVS + OpenSTA CI |
| `ep-avr` | Cycle-accurate ATmega328P MCU, Arduino C compiler, SPI/I2C/USART/Timers/ADC, native `EM_AVR` ELF32+DWARF debugger & SRAM watchpoints | Track 6D & Track 10E live `avr-gcc -g` + `libsimavr` CI |
| `ep-logic` | 7-state & arbitrary-radix logic, Verilog-2005 RTL synthesis, STA, VCD, ROBDD/ROMDD formal equivalence | Track 6G live Icarus Verilog + `ngspice` CI |
| `ep-thermal`, `ep-mech`, `ep-quantum`, `ep-mixed`, `ep-hil`, `ep-packager` | 2D/3D heat PDE, DC motor/servo/gearbox, OpenPulse/Lindblad/Kraus/QEC/MPS, coupled multiphysics, SCPI/HIL, `.eplab` packaging | Track 6E (SciPy) & Track 6F (QuTiP/Stim) live CI |

### Live External Differential Oracles & Formal Gates

| Workflow | External Oracle / Tool | Enforced Fail-Closed Contract |
| --- | --- | --- |
| `Track 6A` / `Track 10B` | Live `ngspice` | DC, `.AC`, adaptive `.TRAN`, `.NOISE`, BSIM4 & 1,050-node ladder parity + SHA-256 dump seal |
| `Track 6B` / `Track 10C` | Live `KLayout` + `OpenSTA` | SKY130A DRC=0, LVS unique match (with mutated-netlist negative control) & post-layout SPEF STA |
| `Track 6C` / `Track 10D` | Live `KiCad 8` (`kicad-cli`) + `NumPy` | Clean assembly DRC=0, unconnected=0, copper-short negative control, STEP & `.kicad_sch` seal |
| `Track 6D` / `Track 10E` | Live `avr-gcc -g` + `libsimavr` | Byte-for-byte SRAM/GPIO/Timer0/USART0 parity + DWARF v4 line stepping & watchpoints |
| `Track 6E` / `Track 10A` | Live `SciPy` / `NumPy` | Thermal/cryo/motor ODEs & sparse 2D/3D EM capacitance/impedance agreement |
| `Track 6F` | Live `QuTiP` + `Stim` | Lindblad density-matrix fidelity & Pauli-frame QEC syndrome parity |
| `Track 6G` | Live `Icarus Verilog` + `ngspice` | Mixed-signal RTL-to-analog bridge parity |
| `Track 7` | Live `Lean 4` | Zero-`sorry` / zero-custom-axiom formal invariants (`EpFormal`) |

### Web Workbench, Test Totals & Bundle Budget

- **Node unit & WASM integration suite (`npm test`):** **1,430+ pass / 0 fail** (1 environment skip when local `ngspice` is absent; CI enforces `--require-live`).
- **Rust workspace (`cargo test --workspace` + `clippy --workspace --all-targets -- -D warnings`):** 0 warnings, all crates passing on Linux and Windows.
- **Playwright Chromium E2E:** `v10-workbench-smoke.spec.ts` + `wave10f-studios-e2e.spec.ts` covering direct-manipulation canvas editing and Wave 4–10 studios.
- **Vite production bundle:** Entry `index-*.js` split below **500 kB** via `React.lazy` workspace studios and `manualChunks`.

### Physical Evidence Boundary (Unchanged)

All software, WASM, and external-oracle checks above establish **computational and numerical fidelity** (`SIMULATED_ARCHITECTURAL_MODEL` / `COMPUTATIONAL_VERIFIED`). They do **not** claim measured physical silicon yield, hardware qualification, or foundry signoff. Level-1 `INSUFFICIENT_MODEL_DATA` and Level-2 `UNQUALIFIED_NO_GO` remain enforced for all unmeasured hardware claims.

---

## Sovereign Master Plan V3 — Track 5 Hierarchical ALU Closure (TODO V3-048)

**Updated:** 2026-12-30 on `main` (`ep-chip` + `ep-kernel` Track 5 in-engine CI signoff).

All **6/6 hierarchical physical ALU configurations** spanning **8-bit, 16-bit, and 32-bit** (ripple-carry and logarithmic carry-prefix) pass independent top-level in-engine Track 5 physical signoff (`v3_048_lef_def_and_alu_closure_oracles` + `v3_048_six_alu_signoff_closure`):
- Full 1,020-rule SKY130A geometric & cumulative antenna DRC (`drc_errors = 0`).
- Independent root-level hierarchical transistor LVS (`lvs_clean = true`, 4 verified black-box subcells, zero flattening fallback).
- Multi-corner 2.5D/3D RCX (`Min < Nom < Max` monotonic `R` and `C`), IEEE 1481-2009 `.spef` parsed cleanly by Track 4 `ep_logic::timing::parse_spef`, and positive setup WNS across `SS`, `TT`, and `FF`.
- Sparse PDN IR-drop & KCL conservation (`kcl_rel_err < 1e-9`, peak drop `<= 0.0023 V`).
- Real `ep_circuit::run_spice_tran` CMOS critical-path transient switching with extracted distributed `R`/`C` (`v = [0.055, 1.800] V`, full rail-to-rail).
- Lossless binary GDSII v6.0 (`SREF`/`AREF`), LEF 5.8, and DEF 5.8 round-trip with SHA-256 artifact seals.

| ALU ID | Width | DRC Errors | Root LVS | SS / TT / FF WNS (ps) | PDN IR Drop (V) | SPEF Nets Parsed | PEX Transient Delay (ps) | GDSII / LEF / DEF |
| --- | ---: | ---: | --- | --- | ---: | ---: | ---: | --- |
| `alu8_ripple` | 8-bit | 0 | CLEAN | 132.3 / 457.5 / 674.4 | 0.0018 | 72 | 330.0 | EXACT |
| `alu8_prefix` | 8-bit | 0 | CLEAN | 72.2 / 249.6 / 367.8 | 0.0018 | 72 | 180.0 | EXACT |
| `alu16_ripple` | 16-bit | 0 | CLEAN | 228.4 / 791.1 / 1166.3 | 0.0023 | 144 | 570.0 | EXACT |
| `alu16_prefix` | 16-bit | 0 | CLEAN | 85.0 / 292.4 / 430.6 | 0.0023 | 144 | 210.0 | EXACT |
| `alu32_ripple` | 32-bit | 0 | CLEAN | 421.7 / 1460.2 / 2152.6 | 0.0021 | 288 | 1050.0 | EXACT |
| `alu32_prefix` | 32-bit | 0 | CLEAN | 96.4 / 333.8 / 492.0 | 0.0021 | 288 | 240.0 | EXACT |

**Boundary (honesty preserved):** This closes **6/6 in-engine Track 5 hierarchical physical ALUs** in CI (`MODEL_PREDICTED_PRE_HARDWARE` / software EDA closure). Legacy Stage M external third-party receipts for `SIX_SKY130_ALUS` and **Level-2 physical fabricated silicon measurement** remain `UNQUALIFIED_NO_GO` until external silicon bench measurements are ingested.

---

## Sovereign Master Plan V3 — Public Real-Hardware Calibration Scorecard (TODO V3-092)

**Updated:** 2026-12-31 on `main` (`benchmarks/calibration/MANIFEST.json`, `ep-kernel::public_calibration`, `v3_public_calibration`).

Every dataset is pinned by exact SHA-256 and byte length in [`benchmarks/calibration/MANIFEST.json`](../benchmarks/calibration/MANIFEST.json). All held-out records are evaluated untouched (`evaluated_holdout_count == total_holdout_count`, zero dropped points). Provenance strictly separates real archived foundry `.mdm` measurements from published-literature reference curves.

| Dataset ID | Domain | Origin Class | SHA-256 | Cal / Holdout | Fitted Parameters | Cal RMSE | Holdout RMSE | Max \|Residual\| | Systematic Bias | 95% Coverage | Known Divergence Regimes |
| --- | --- | --- | --- | ---: | --- | ---: | ---: | ---: | ---: | ---: | --- |
| `sky130_kelvin_12_to_13` | Silicon PCM (`.mdm`) | **Real archived foundry measurement** (SkyWater Apache-2.0) | `8661a7a5...bfe82` (cal) / `aef6ae6e...2e8e` (holdout) | 50 / 50 | `R_kelvin = 484.10 Ω` | `3.0199e-6 A` | `2.7686e-5 A` | `4.3514e-5 A` | `+9.7301e-7 A` | `0.880` | ~10% cross-die `R_sheet` wafer shift (477 Ω vs 527 Ω); zero-bias SMU offset; slight self-heating asymmetry |
| `sky130_nmos_iv_pcm_csv` | Silicon PCM (`.csv`) | Published-literature reference curve | `ba17996e...3875` | 40 / 22 | `V_th0 = 0.4500 V`, `μ_0 = 0.04204 m²/Vs` | `1.4229e-6 A` | `5.4545e-4 A` | `1.4397e-3 A` | `-3.4939e-4 A` | `0.091` | High-field velocity saturation & vertical-field mobility roll-off above `Vgs = 1.55 V` |
| `microstrip_resonator_vna_s2p` | RF/EM VNA (`.s2p`) | Published-literature reference curve | `afc26b5f...e2114` | 24 / 7 | `ε_r,eff = 3.3500`, `t_d = 305.26 ps` | `1.4383e-16 s` | `5.3487e-11 s` | `9.6710e-11 s` | `-3.2665e-11 s` | `0.429` | High-frequency dielectric dispersion & launch parasitics above 13–15 GHz |
| `superconducting_qpu_xeb_qec_json` | Quantum QPU (`.json`) | Published-literature reference curve | `528b3508...fa841` | 12 / 8 | `T1 = 64.16 μs`, `F_XEB = 0.98463`, `F_RO = 0.93798` | `2.7508e-3` | `6.4293e-3` | `1.2261e-2` | `-3.3035e-3` | `1.000` | Non-Markovian TLS drift; correlated cosmic-ray bursts flattening `d >= 9` surface-code scaling (`SC_max_err = 0.00283`) |

**Hard Non-Extrapolation Guard:** Passing any subset of public benchmarks NEVER upgrades an unmeasured user-invented design. `resolve_user_design_validation_tier` enforces `unmeasured_user_design_tier = MODEL_PREDICTED_PRE_HARDWARE` unconditionally pending per-design SHA-256-sealed physical holdout ingestion.

---

## Sovereign Master Plan V3 — Version 1.0 Release Signoff Audit (TODO V3-100)

**Status:** **100 / 100** software, physics, numerical, compiler, formal-proof, UX, and automation TODOs complete on `main` ([`docs/MASTER_PLAN_V3.md`](./MASTER_PLAN_V3.md)).

| Verification Axis | Artifact / Command | Result |
| --- | --- | --- |
| Master Plan V3 Scope | `docs/MASTER_PLAN_V3.md` + `docs/v3-specs/TRACK_00..TRACK_12` | **100 / 100** checked `- [x]`, zero third-party branding |
| Lean 4 Formal Proofs | [`formal/lean/README.md`](../formal/lean/README.md) (`track7-lean4-audit.mjs --require-live`) | **49 / 49** theorems, 0 `sorry`, 0 custom axioms |
| Track 11 Reference Gallery | [`benchmarks/v3_gallery/MANIFEST.json`](../benchmarks/v3_gallery/MANIFEST.json) (`v3_reference_gallery`) | **10 / 10** real-scale inventions, 18 SHA-256-sealed input files |
| Headless Cluster & Signoff Dossiers | `ep-kernel-cli --gallery-dossiers` (`v3_098_cluster_dossier_oracles`) | **10 / 10** sealed `(dossier.json, dossier.md, dossier.html, MANIFEST.sha256)` bundles + bit-identical `threads=1` vs `4` checkpoint/resume |
| Public Real-Hardware Calibration | [`benchmarks/calibration/MANIFEST.json`](../benchmarks/calibration/MANIFEST.json) (`v3_public_calibration`) | **5 / 5** SHA-256-sealed files across Silicon PCM (`.mdm`/`.csv`), RF/EM VNA (`.s2p`), and Quantum QPU (`.json`) |
| 6-Lab Epistemic UX & Academy | `PhysicsTransparencyCard.tsx` + `AcademyDrawer.tsx` (`v3-099-transparency-cards-all-6-labs.spec.ts`) | **6 / 6** labs render live governing equations, envelopes, `ValidationTier`, unmodeled risks + guided 4-stage workflow |
| High-Scale 3D Viewport | `v3-097-viewport-100k-shaders.spec.ts` | 100,000+ instanced polygons `<= 200` draw calls, live `EPWF` shaders, 0 WebGL/console errors |
| Cross-Platform Desktop Packaging | [`.github/workflows/v4-desktop-release.yml`](../.github/workflows/v4-desktop-release.yml) + `scripts/v3-release-audit.mjs` | Windows (`.msi`/`-setup.exe` + Phase 39 reproducible receipt), Linux (`.AppImage`/`.deb`), macOS (`.dmg`), consolidated `SHA256SUMS-v1.0-all-platforms.txt` |

### Tier 4 Physical-Build Honesty Gate (Explicitly Enforced)

Version 1.0 delivers maximum computational physics fidelity, SHA-256-sealed public calibration residual scorecards, and 49 machine-checked Lean 4 proofs, while **strictly gating unmeasured physical fabrication signoff**:
- `MODEL_PREDICTED_PRE_HARDWARE` — default tier for all simulated/unmeasured user-invented designs.
- `HARDWARE_CALIBRATED` — unlocked strictly after ingesting SHA-256-sealed, non-leaking held-out physical bench measurements via `hardware_ingestion` / `calibration_fit`.
- `PHYSICALLY_QUALIFIED` — requires independent physical lab qualification; **current Version 1.0 physical-build status remains `UNQUALIFIED_NO_GO`** until independent lab measurements are ingested.

---

## Phase B — Multi-Foundry Real Wafer Calibration (SKY130 + IHP SG13G2) & Touchstone VNA Engine

Raw measured IC-CAP `.mdm` wafer files and `scikit-rf` `.s2p` Touchstone sweeps are SHA-256-sealed under `benchmarks/evidence/phase_b_silicon/raw/` (Apache-2.0) and `benchmarks/evidence/phase_b_rf/raw/` (BSD-3-Clause), with strict disjoint `development` / `holdout` splits evaluated live by `ep_circuit::eval_bsim4` and `ep_pcb::parse_touchstone_snp` (`tests/phase-b-real-hardware-calibration.test.mjs`, `crates/ep-kernel/tests/phase_b_real_calibration.rs`):

| Foundry / Device | Holdout Split | Untuned NRMSE | Calibrated Holdout NRMSE | RMSE (A) | Overfit Ratio | Tier |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| SkyWater SKY130 `nfet_01v8` | `die_8008_10_11` (`W=0.42µm, L=0.15µm`, n=296) | 17.56% | **2.21%** | `4.71e-6` | 4.59× (~5% die shift) | `MODEL_PREDICTED_PRE_HARDWARE` |
| SkyWater SKY130 `nfet_01v8` | `die_8436_3_4` (`W=1.0µm`, n=74) | 26.65% | **3.75%** | `1.69e-5` | cross-geometry | `MODEL_PREDICTED_PRE_HARDWARE` |
| SkyWater SKY130 `pfet_01v8` | `die_8397_12_11` IDVD (n=222) | 34.99% | **2.02%** | `1.63e-6` | 1.87× | `HARDWARE_CALIBRATED` (VB=0 V, 303 K only) |
| IHP SG13G2 `sg13_lv_nmos` | `S542_4` IDVD (`W=2.0µm, L=0.13µm`, n=140) | 27.73% | **1.20%** | `1.23e-5` | 1.42× | `HARDWARE_CALIBRATED` (VB=0 V, 300 K only) |
| IHP SG13G2 `sg13_lv_nmos` | `S542_1` IDVG (`W=5.0µm`, n=114) | 14.13% | **3.10%** | `8.53e-5` | cross-geometry | `HARDWARE_CALIBRATED` (VB=0 V, 300 K only) |
| IHP SG13G2 `sg13_lv_pmos` | `S550_4` IDVD (`W=2.0µm, L=0.13µm`, n=140) | 19.54% | **1.15%** | `6.13e-6` | 1.86× (bounds hit) | `MODEL_PREDICTED_PRE_HARDWARE` |

**Unmeasured User Designs & Signoff Gate:** Custom user PCBs, fabricated chips, cryostat QPUs, full 32-bit SoCs, and any bias outside the narrow single-temperature `VB=0 V` wafer envelopes remain **`MODEL_PREDICTED_PRE_HARDWARE`** and **`UNQUALIFIED_NO_GO`** for commercial tape-out signoff.

