# Electrophysics Lab — Master Plan v3 (Industry-Grade Depth, Uncapped Native Engine & Freeform Invention)

> **Status:** Active Execution Plan (supersedes `MASTER_PLAN_V2.md`, completed 17/17 at commit `cf1c1b5`, 47/47 CI green).
> **Scope Boundary:** Covers every software, mathematical, compiler, solver, UX, differential-oracle, and public-measurement-calibration gap required to reach real engineering-grade depth. Physical lab hardware fabrication/acquisition (Tier 4 hardware qualification) remains explicitly gated as `UNQUALIFIED_NO_GO` until independent physical lab measurements are performed.
> **Benchmark Baseline:** Audited directly against 23 open-source industry/research stacks (~7.4M lines: Xyce, Yosys, OpenLane 2 + 42 CI tapeout designs, SkyWater SKY130 PDK, Ibex, LiteX, Chipyard, Vortex, Digital, QuTiP, Qiskit Core, Qiskit Metal, Cirq, Stim, PyMatching v2, qsim, Qualtran, OpenFermion, PennyLane, QICK, ARTIQ, qBraid).

---

## 0. Non-Negotiable V3 Engineering Charter (No Slop, No Artificial Squeeze)

1. **No Artificial Binary Squeeze (Desktop-First Uncapped Engine):**
   - **Remove the artificial 10 MiB WASM ceiling** (`scripts/build-kernel-wasm.mjs` and `.github/workflows/v4-rust-kernel.yml`). Never degrade physics, substitute lookup tables for real models, or cap solver fidelity to hit an arbitrary WASM size target.
   - Native desktop (`ep-kernel`, `ep-kernel-cli`, Tauri) runs **uncapped**: native multi-threading, SIMD, full compact device models, full PDK rule packs, and high-scale sparse/FEM/quantum solvers.
   - Browser `wasm32-unknown-unknown` remains supported with telemetry-only size reporting (and lazy per-lab module splitting if needed), never blocking native depth.
2. **Zero Preset-Only Slop (Arbitrary User Inventions Everywhere):**
   - No new solver or IPC endpoint may ship as a preset-only string stub. Every engine MUST accept arbitrary user-authored specifications (custom netlists, Verilog/SV, acausal DAEs, Stim/QASM circuits, layouts, waveforms) end-to-end from the 3D/2D workbench UI and `ep-kernel-cli`.
3. **Two-Tier Depth Strategy (Own the Core + Orchestrate Industry Signoff):**
   - **Native Rust Core (`ep-kernel`):** Own fast interactive solvers, cross-domain multiphysics coupling (acausal DAE, electro-thermal, mixed-signal co-sim), high-speed QEC decoding, statistical yield/UQ, and unified 3D/CAD authoring.
   - **Sealed Native Signoff Orchestration (`sidecar_gate.rs`):** Orchestrate locally installed open-source signoff engines (OpenVAF/OSDI, Xyce/ngspice, Yosys/OpenROAD/OpenSTA/Magic/Netgen/KLayout, Palace/ElmerFEM, Verilator/Spike) via SHA-256-sealed manifests and standard interchange formats—bringing real tapeout-grade signoff into one unified workbench without rewriting 7M lines of C++ from scratch.
4. **Anti-Slop & Evidence Discipline (Research -> Plan -> Build -> Verify):**
   - Before coding any TODO: (a) inspect exact target files & schemas, (b) write a short design note with mathematical invariants & failure modes, (c) implement modular, zero-warning code (`#![forbid(unsafe_code)]` where applicable; explicit audited boundary only for SIMD/OSDI FFI), (d) prove correctness with positive + adversarial + external-oracle differential tests.
   - Every commit MUST pass before checking off `- [x]`:
     - `cargo fmt --all -- --check`
     - `cargo clippy --workspace --all-targets -- -D warnings`
     - `cargo check -p ep-core --target wasm32-unknown-unknown` & `cargo check -p ep-kernel-wasm --target wasm32-unknown-unknown`
     - `cargo test --workspace --locked`
     - `node scripts/build-kernel-wasm.mjs` & `node scripts/run-wasm-tests.mjs` (zero-skip)
     - `node --test tests/master-plan-integrity.test.mjs` & **100% green GitHub Actions on `main`**.
   - **Epistemic Honesty (Law 5):** Never label synthetic trials or cross-solver parity as physical hardware qualification. Only SHA-256-sealed held-out real measurements can promote `ValidationTier` to `HARDWARE_CALIBRATED`.

---

## Track V3-0: Unshackle Engine Architecture & Eliminate Preset-Only Stubs (`ep-core`, `ep-kernel`, `apps/electrophysics-3d`)

*Goal: Remove the artificial 10 MiB WASM squeeze, lift desktop solver caps, and convert all 11 V2 preset-only endpoints into arbitrary user-input engines wired into the workbench UI.*

- [ ] **TODO V3-0.1 (Remove 10 MiB WASM Hard Ceiling & Establish Desktop/WASM Tiering):** Convert the 10 MiB hard failure in `scripts/build-kernel-wasm.mjs` and `.github/workflows/v4-rust-kernel.yml` into non-blocking size telemetry, document native-uncapped vs. browser-interactive build profiles in `docs/ARCHITECTURE.md`, and verify zero regression across all CI workflows.
- [ ] **TODO V3-0.2 (Separate Native Desktop vs. Interactive Browser Admission Budgets):** Upgrade `ep-core/src/admission.rs` with explicit `ExecutionProfile::{BrowserInteractive, NativeDesktop, NativeSignoff}` budgets so desktop users are never trapped behind 64-node MNA, 128x128 thermal, or 6-qubit interactive caps, while preserving strict fail-closed memory/OOM guards.
- [ ] **TODO V3-0.3 (Arbitrary-Input IPC Contracts for All 11 V2 Engines):** Upgrade all 11 preset-only `LivePayload` variants (`RtlCompile`, `AccelPipeline`, `BusFabricDebug`, `PnsRoute`, `DrcConstraints`, `QuantumTranspile`, `QuantumTrajectory`, `QecDemDecode`, `QuantumCalibrationFt`, `AcausalDaeCompile`, `FmiCoSim`) to accept full user-authored payloads (raw Verilog, `.stim`/`.dem`, OpenQASM, acausal equations, board nets, FMI XML) alongside optional starter presets, with schema validation and fail-closed error reporting.

---

## Track V3-1: True Freeform 3D Invention UX & Multi-Scale Solver Closure (`apps/electrophysics-3d`, `ep-kernel`)

*Goal: Deliver Digital-class freeform authoring freedom across all 6 lifecycle domains—zero preset lock-in, live netlist-to-solver compilation, live multi-scale drill-down, and real-time 3D fault pinpointing.*

- [ ] **TODO V3-1.1 (Unrestricted Freeform Authoring & Hierarchical Subcircuits in 3D Workbench):** Upgrade `freeformScratchpadModel.mjs` and the 5 studio panels (`Silicon`, `Logic`, `SoC`, `Board`, `Quantum`) so users can place, connect, edit parameters, group into reusable hierarchical subcircuits, and simulate arbitrary custom devices/gates/equations/circuits directly against the live Rust/WASM kernel (wiring all 11 V2+V3 engines into the React UI, zero dead backend endpoints).
- [ ] **TODO V3-1.2 (Live Multi-Scale Drill-Down with Real Netlist & Solver Handoff):** Replace the static `NET_MAPPING_TABLE` in `multiScaleDrilldownModel.mjs` with a live hierarchical net/port graph bridging `Full System -> PCB -> Package -> Silicon Die / QPU -> Transistor / Gate`, propagating real boundary voltages, currents, impedances, heat fluxes, and timings between scales.
- [ ] **TODO V3-1.3 (One-Click Multi-Physics Stress Sweep, Live Hazard Detection & 3D Fault Pinpointing):** Wire one-click PVT/thermal/SOA/SI-PI/QEC stress sweeps in `stressPinpointModel.mjs` directly to `ep-kernel` live solvers and `PhysicsBuildSuccessReport`, highlighting exact failing nodes/components in 3D with transparent `ValidationTier`, Wilson 95% CI, and unmodeled-risk disclosures.

---

## Track V3-2: Foundry-Grade Silicon, Authentic Statistical PDK & Analog Depth (`ep-circuit`, `ep-chip`, `ep-core`)

*Goal: Close the gap between 2-transistor lookup tables / synthetic yield and real SKY130A / OSDI compact-model circuit & hierarchical silicon signoff.*

- [ ] **TODO V3-2.1 (OSDI / Verilog-A Compact Model Bridge & Full SKY130 29-Device Coverage):** Implement a clean-room OSDI (OpenVAF) native compact-model loader behind a native feature flag (enabling real compiled BSIM4, BSIM-CMG/ASAP7, PSP103, HICUM, VBIC models) and expand the pure-Rust SKY130 device pack beyond `nfet_01v8`/`pfet_01v8` to cover LVT/HVT, 5V/20V HV, ESD, MIM/VPP capacitors, and poly/diff resistors.
- [ ] **TODO V3-2.2 (Authentic Statistical PDK Process + Mismatch Monte Carlo Engine):** Replace synthetic yield placeholders with active correlated process + Pelgrom local-mismatch sampling (`mc_mm_switch` semantics anchored to SKY130A corner/mismatch parameters) and run an automated, reproducible **4,000-trial primitive + 2,400-trial ALU** Monte Carlo campaign emitting Wilson 95% CIs and honest failure-mode attributions.
- [ ] **TODO V3-2.3 (Hierarchical 8-bit & 16-bit Multi-Macro ALU Physical Signoff):** Close the open `0/6` hierarchical ALU gap in `VERIFICATION_STATUS.md`: upgrade `ep-chip/src/alu_pnr.rs`, `lvs.rs`, and `rcx.rs` so full 8-bit and 16-bit hierarchical ALUs pass independent top-level DRC=0, root-level transistor LVS, and multi-corner RCX/SPEF + STA signoff (verified differentially against KLayout/Magic/Netgen/OpenSTA in CI).
- [ ] **TODO V3-2.4 (Stiff Nonlinear/Inductive/BJT-MOSFET Corners & Multi-Tone Harmonic Balance):** Harden `ep-circuit` transient and DC homotopy solvers against adversarial stiff switching/inductive/BJT-MOSFET circuits (cross-checked against `ngspice`/`Xyce` test benches) and extend `harmonic_balance.rs` to multi-tone intermodulation (IP3/mixer) and periodic AC/noise analysis.

---

## Track V3-3: Production RTL-to-GDS Orchestration & Linux-Capable RISC-V SoC (`ep-logic`, `ep-chip`, `ep-kernel`)

*Goal: Move from toy `alu8.v` and behavioral CPU models to real OpenLane 2 / Chipyard-class RTL-to-GDS signoff and lockstep-verified RISC-V SoCs.*

- [ ] **TODO V3-3.1 (OpenLane-Style Sealed Signoff Flow Engine in `ep-kernel`):** Upgrade `sidecar_gate.rs` and `rtl_to_gds.rs` into a typed, resumable step/state/checker flow orchestrator (modeled on OpenLane 2's Step/State/Metrics architecture) supporting both the built-in pure-Rust interactive flow and SHA-256-sealed native signoff runs (Yosys/ABC, OpenROAD, OpenSTA, Magic, Netgen, KLayout, Verilator).
- [ ] **TODO V3-3.2 (Real External RTL Regression Suite & SystemVerilog / Formal Equivalence Upgrade):** Expand `ep-logic` Verilog/SystemVerilog elaboration (parameterized `generate`, multi-dimensional memories, signed arithmetic, FSM extraction) and add an automated regression suite against real open-source tapeout cores (`spm`, `zipdiv`, `xtea`, `picorv32a`, `aes`, `usb_cdc_core`) with SMT2/BTOR2 formal equivalence checking.
- [ ] **TODO V3-3.3 (Linux/Zephyr-Capable RV32/RV64 SoC with MMU, Cache Coherence & Lockstep RVFI):** Upgrade `ep-chip` with Sv32/Sv39 virtual memory (TLB + page-table walker), L1 I/D caches, CLINT/PLIC interrupts, UART/SPI/DMA peripherals, and an Ibex/CoSpike-style lockstep RVFI verification harness booting real compiled bare-metal/Zephyr ELF images with DWARF debugging.

---

## Track V3-4: Full-Wave 3D EM, High-Layer PCB SI/PI & Closed-Loop Mixed-Signal Co-Sim (`ep-em`, `ep-pcb`, `ep-mixed`, `ep-avr`)

*Goal: Replace electrostatic-only EM approximations with full-wave Maxwell physics, scale PCB signoff to high-layer boards, and close real firmware-to-analog feedback loops.*

- [ ] **TODO V3-4.1 (3D Full-Wave Maxwell Eigenmode & S-Parameter FEM Solver + Sealed Palace/Elmer Adapter):** Extend `ep-em` beyond Laplace-Poisson electrostatics to frequency-domain curl-curl Maxwell vector FEM (Nedelec edge elements) for 3D cavity/package eigenmodes, CPW/microstrip multi-port S-parameters, and superconducting qubit EPR/LOM extraction, with a sealed native Palace/ElmerFEM signoff adapter.
- [ ] **TODO V3-4.2 (High-Layer 6–12L PCB PDN Impedance, Crosstalk & Manufacturing DFM):** Upgrade `ep-pcb` to support 6–12+ layer stackups, frequency-domain PDN target-impedance analysis with decap placement sensitivity, coupled multi-aggressor S-parameter crosstalk, and full fab DFM checks (acid traps, sliver checks, silkscreen-over-pad, solder-mask bridge).
- [ ] **TODO V3-4.3 (Closed-Loop Mixed-Signal Firmware-Analog-Thermal Co-Simulation):** Close the `ep-avr` / `ep-chip` <-> `ep-circuit` <-> `ep-thermal` loop (`PWM timer -> MOSFET gate driver -> inductive buck/motor stage -> self-heating -> analog sense filter -> ADC -> firmware PID ISR`) with exact event-rollback synchronization and oscilloscope/logic-analyzer waveform capture.

---

## Track V3-5: Hardware-Calibrated Quantum Physics, High-Throughput QEC & Compiled FT Algorithms (`ep-quantum`)

*Goal: Close the gap against QuTiP, Cirq, PyMatching v2, qsim, Qualtran, and OpenFermion.*

- [ ] **TODO V3-5.1 (Non-Markovian / Floquet / Bloch-Redfield Open-System Physics & QPU EM-to-Yield Bridge):** Upgrade `ep-quantum` with high-order adaptive ODE integrators (Vern7/Tsit5), Bloch-Redfield / Floquet-Markov / $1/f$ flux-noise + TLS baths, multi-qubit qutrit/qudit crosstalk Hamiltonians derived directly from Track V3-4 3D EM EPR/LOM extraction, and automatic propagation into `PhysicsBuildSuccessReport`.
- [ ] **TODO V3-5.2 (High-Throughput SIMD/Rayon Statevector & Radix-Heap Sparse Blossom to $d \ge 39$):** Add multi-threaded (`rayon`) and SIMD-accelerated kernels for `trajectory_sim.rs` and bit-packed Pauli-frame sampling, upgrade `dem_blossom.rs` with a radix-heap event queue, correlated/negative-weight edges, and full `.stim` grammar (`REPEAT`, `MPP`, `CORRELATED_ERROR`, heralded erasures), benchmarked differentially against Stim and PyMatching v2 up to $d = 39$.
- [ ] **TODO V3-5.3 (Compiled Fault-Tolerant Subroutine Graph & Fermionic Hamiltonian Costing):** Replace formula-only FT estimates in `calibration_ft.rs` with a typed composable subroutine call-graph compiler (Qualtran/OpenFermion-inspired: ripple/carry-lookahead adders, unary-iteration QROM, Jordan-Wigner/Bravyi-Kitaev & double-factorized/THC chemistry Hamiltonians, Ross-Selinger synthesis) that counts actual compiled Clifford/T/Toffoli/ancilla resources and verifies small instances by simulation.

---

## Track V3-6: Public Real-Hardware Calibration Datasets, Instrument Bridges & Authentic Yield Optimization (`ep-kernel`, `ep-core`)

*Goal: Exercise and prove the full `MODEL_PREDICTED -> HARDWARE_CALIBRATED` pipeline using publicly published, SHA-256-sealed physical measurement datasets and real lab instrument formats—without requiring new physical hardware purchases.*

- [ ] **TODO V3-6.1 (Lab Instrument & Open Measurement Data Importers — Touchstone `.s2p`, SCPI/CSV, sigrok `.sr`, QPU Shot Logs):** Add fail-closed parsers in `ep-kernel/src/hardware_ingestion.rs` for real Touchstone S-parameter files (`.s1p`/`.s2p`/`.s4p`), oscilloscope/sigrok captures, wafer PCM `.mdm`/CSV files, and superconducting QPU shot/XEB/calibration JSON/b8 logs.
- [ ] **TODO V3-6.2 (Public Physical-Measurement Calibration Benchmarks & Honest Residual Scorecards):** Ingest publicly archived, provenance-pinned real physical datasets (e.g., SkyWater open wafer characterization specimens, published open VNA microstrip/resonator `.s2p` measurements, and public superconducting QPU XEB/surface-code shot datasets) through strict cal/holdout splits, publishing honest predicted-vs-measured error bars and failure disclosures (while keeping unmeasured user designs strictly at `MODEL_PREDICTED_PRE_HARDWARE`).
- [ ] **TODO V3-6.3 (Authentic Physics-Driven Yield Optimization & Real-Design Example Gallery):** Replace synthetic yield loops in Co-Inventor with authentic multi-corner physics-driven yield optimization (Nelder-Mead/SPSA/LHS over real MNA/STA/EM/QEC evaluators) and ship a curated gallery of complete end-to-end real example inventions (buck converter PCB, 8-bit SKY130 ALU, RV32 SoC, coupled transmon QPU) verified on every CI run.

---

## Execution & Check-Off Protocol (Zero Slop)

1. Execute TODOs strictly in track order starting at **TODO V3-0.1**.
2. **Research First:** Inspect all target source files, data packs, and CI workflows before proposing any edit.
3. **No Slop / No Preset Stubs:** Every PR/commit must wire real arbitrary-input execution, include positive + fail-closed adversarial tests, and stay strictly warning-free.
4. **Full Verification Gate:** Run `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `wasm32` checks, `cargo test --workspace --locked`, WASM build + zero-skip WASM tests, and `master-plan-integrity.test.mjs`.
5. **Seal on GitHub:** Flip `- [ ]` to `- [x]` in `docs/MASTER_PLAN_V3.md`, commit cleanly, push to `origin/main`, and confirm **100% green GitHub Actions** before advancing to the next TODO.