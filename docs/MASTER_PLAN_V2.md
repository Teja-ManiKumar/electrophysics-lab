# Electrophysics Lab — Master Plan v2 (Industry-Grade Physics & Compiler Depth)

> **Status:** Active Execution Plan (follows 100% completion of [`MASTER_PLAN.md`](./MASTER_PLAN.md) at commit `cd3e78c`, 47/47 CI green).
> **Vision:** One unified, fail-closed, desktop-first multi-scale hardware engineering workbench where users invent arbitrary hardware across all 5 labs (Transistors & Silicon -> Digital Logic -> CPU/GPU/TPU & SoC -> PCB & Packaging -> Quantum Hardware & QEC) and receive a physically grounded **Real-World Build Success %** tied directly to open fabrication exports and held-out bench calibration.

---

## 0. Non-Negotiable Engineering Charter

1. **Desktop-First Native Engine, Lean Browser WASM:**
   - The native desktop app (Tauri + native Rust `ep-kernel` + `ep-kernel-cli`) is the primary high-performance execution target (native SIMD, multi-threading, large datasets, unlimited memory budgets within admission controls).
   - The browser `wasm32-unknown-unknown` target remains supported and bit-identical for interactive core physics, enforced under a hard **`<= 10 MiB` uncompressed WASM size ceiling**. Large foundry rule packs and cell timing libraries MUST live in SHA-256-sealed external data packs rather than bloating the compiled WASM binary.
2. **100% Clean-Room Originality:**
   - Zero copied third-party code and zero borrowed third-party product branding in module or feature names.
   - All modules use original Electrophysics Lab naming and target strictly **open interchange standards** (SPICE `.cir`, GDSII, SPEF, Liberty `.lib`, Verilog-2005, AIGER/SMT2, RVFI, Wishbone/AXI-Lite, KiCad S-expr, Gerber RS-274X, OpenQASM 2/3, `.dem`, FMI 2.0, ELF32/DWARF) and open physical process nodes (SKY130A).
3. **Dual-Tier Truth & Law 5 Honesty:**
   - **Tier 1:** High-ROI mathematical, physical, and compiler algorithms implemented cleanly in pure Rust inside `ep-kernel` (`#![forbid(unsafe_code)]` where applicable, deterministic, fail-closed).
   - **Tier 2:** Independent open-source solvers run in CI differential oracle harnesses (and optional SHA-256-sealed native CLI cross-check adapters when installed locally) to anchor accuracy within strict numerical tolerances.
   - Uncalibrated components always report `UNKNOWN`; simulated survival remains `MODEL_PREDICTED_PRE_HARDWARE` until SHA-256-sealed held-out physical bench data passes Section 9.1.2 ingestion (`HARDWARE_CALIBRATED`).
4. **Quality Over Quantity (Zero Slop):**
   - Every TODO is atomic, minimal, modular, and strictly verified before commit:
     - `cargo fmt --all -- --check`
     - `cargo clippy --workspace --all-targets -- -D warnings`
     - `cargo check -p ep-core --target wasm32-unknown-unknown` & `cargo check -p ep-kernel-wasm --target wasm32-unknown-unknown`
     - `cargo test --workspace --locked` (or targeted crate + full workspace gate per milestone)
     - `node scripts/build-kernel-wasm.mjs` (`<= 10 MiB`) & `node scripts/run-wasm-tests.mjs` (zero-skip)
     - `npm test` & **100% green GitHub Actions** on `main` before moving to the next TODO.

---

## Track V2-1: Foundry Silicon & Analog Depth (`ep-circuit`, `ep-chip`, `ep-core`)

*Goal: Close the gap between simplified analytical/table silicon models and real 130nm foundry DRC/antenna/RCX signoff and stiff/RF circuit physics.*

- [x] **TODO V2-1.1 (SKY130A Foundry Rule-Table Engine — Full Stack, Antenna & RCX):** Ingest the authoritative SKY130A periphery rule geometry, full GDS layer table (`li1`–`met5`, vias, taps, wells), antenna ratio rules (with diode bonus), and layer-accurate fringe/parallel RCX tables into a SHA-256-sealed data pack driving `ep-chip` DRC, antenna signoff, and parasitic extraction.
- [x] **TODO V2-1.2 (Stiff Continuation, Adaptive BDF-2/Gear & Lossy Transmission Lines):** Upgrade `ep-circuit` with Pseudo-Transient Continuation and homotopy/Gmin ramping for stiff nonlinear DC convergence, adaptive BDF-2/Gear LTE time-step control, and a causal lossy transmission-line (`LTRA`) convolution model; verify against external SPICE oracle in CI.
- [x] **TODO V2-1.3 (Harmonic Balance RF Solver & Compact Self-Heating Models):** Implement a periodic steady-state Harmonic Balance (`HB`) solver for RF/oscillator circuits and upgrade compact MOSFET/junction-diode models (`BSIM4` + junction capacitance + thermal self-heating node) to `< 1%` differential error against external SPICE across subthreshold, linear, saturation, and AC/noise.

---

## Track V2-2: Production RTL Compiler & ASIC Signoff Flow (`ep-logic`, `ep-kernel`)

*Goal: Replace the small Verilog-2005 subset lowering with a real word-level compiler IR, Liberty `.lib` technology mapping, and a multi-stage ASIC signoff pipeline.*

- [x] **TODO V2-2.1 (Word-Level Netlist IR & Core Optimization Passes):** Build a clean word-level RTL intermediate representation (`Wire`, `Cell`, `Process`) in `ep-logic` with procedural `always` lowering, constant folding, algebraic simplification, common-subexpression elimination, mux-tree pruning, FSM state extraction, and register/memory array inference.
- [x] **TODO V2-2.2 (Liberty `.lib` NLDM Parser & AIG Cut-Based Techmapper):** Implement a fail-closed Liberty `.lib` parser (2D slew/load delay, transition, and internal power LUTs) and an And-Inverter Graph (AIG) cut-based technology mapper targeting the full SKY130A combinational and sequential standard-cell library (removing the 96-cell limit).
- [x] **TODO V2-2.3 (ASIC Signoff Pipeline, Hazard Analysis & Formal Equivalence Gate):** Add Clock Tree Synthesis (CTS) skew estimation, post-route antenna diode repair, IR-drop rail checking, static/dynamic combinational hazard detection, and standard **AIGER / SMT2** formal equivalence obligation export verified on real multi-hundred-gate Verilog benchmarks (e.g., multiplier, GCD, FSM, barrel shifter).

---

## Track V2-3: Silicon-Proven Compute & SoC Fabric (`ep-chip`, `ep-kernel`)

*Goal: Elevate CPU, systolic TPU, SIMT GPU, and SoC composition from analytical twins to formal-trace-verified, bus-accurate, debuggable hardware architectures.*

- [x] **TODO V2-3.1 (RVFI Formal Retirement Trace, PMP & ISA Compliance):** Add a complete RISC-V Formal Interface (RVFI) per-instruction retirement trace stream (`valid`, `insn`, `rs1/rs2/rd`, `pc`, `mem_addr/mask/data`), Physical Memory Protection (PMP) region enforcement, and an automated ISA compliance + lockstep differential test harness.
- [x] **TODO V2-3.2 (Decoupled Systolic TPU & Cycle-Accurate SIMT GPU Pipeline):** Upgrade the systolic TPU engine to decoupled Load/Execute/Store controllers with banked SRAM scratchpad + accumulator addressing, OS/WS dataflows, and DMA bus contention; upgrade the SIMT GPU engine with warp scheduler, IPDOM reconvergence stack, banked LSU/MSHR cache hierarchy, barrier unit, atomic operations, and tensor-core pipeline.
- [x] **TODO V2-3.3 (Synthesizable Bus Fabric, On-Chip Logic Capture & GDB Debug Stub):** Implement typed Wishbone, AXI-Lite, CSR, and Stream interconnect fabric generators with CDC checks and synthesizable Verilog RTL emission, paired with a triggerable on-chip trace buffer and a native CLI GDB Remote Serial Protocol (RSP) debug bridge.

---

## Track V2-4: Advanced PCB Layout & Constraint Engine (`ep-pcb`)

*Goal: Move from basic A* octilinear routing and fixed rules to obstacle-aware PCB routing, declarative DRC constraints, and full modern KiCad library interoperability.*

- [x] **TODO V2-4.1 (Walkaround / Push-and-Shove Router & Diff-Pair Phase Tuning):** Upgrade `ep-pcb` routing with obstacle walkaround, clearance-preserving shove-aside negotiation, teardrop/via-stitching generation, and coupled differential-pair intra-pair skew/phase matching.
- [x] **TODO V2-4.2 (Declarative DRC Constraint Engine & Full KiCad Library Interop):** Implement a declarative S-expression custom DRC constraint evaluator (netclass clearances, HV creepage, diff-pair skew, annular rings, solder-mask/silkscreen bridges) and lossless `.kicad_sym` / `.kicad_mod` / `.kicad_pcb` round-trip verified against `kicad-cli` in CI.

---

## Track V2-5: Compiler-Grade Quantum & Fault-Tolerant QEC (`ep-quantum`)

*Goal: Deliver real hardware-topology quantum compilation, high-speed noisy simulation past 6 qubits, general circuit-to-DEM QEC compilation with Sparse Blossom decoding, and fault-tolerant resource costing.*

- [x] **TODO V2-5.1 (Rust `DAGCircuit` & Hardware-Aware Quantum Transpiler):** Build a DAG circuit IR in `ep-quantum` with composable transpiler passes: SABRE layout & SWAP routing, VF2 subgraph mapping, KAK 2-qubit unitary decomposition, 1-qubit Euler consolidation, ASAP/ALAP hardware scheduling, dynamical decoupling insertion, and sparse Pauli-Lindblad noise channels.
- [x] **TODO V2-5.2 (Multi-Qubit Gate Fusion, Native SIMD & Noisy Trajectories):** Accelerate statevector and noisy simulation using 2Q–4Q gate fusion, native SIMD vectorization (with scalar WASM fallback), and Monte Carlo quantum-trajectory unravelling so noisy circuits scale cleanly to 16–20+ qubits on desktop.
- [ ] **TODO V2-5.3 (General Circuit-to-DEM Compiler & Sparse Blossom MWPM Decoder):** Implement a general noisy Clifford circuit parser and sparse reverse Pauli-frame tracker compiling arbitrary QEC circuits into standard Detector Error Models (`.dem`), paired with a clean-room Rust **Sparse Blossom MWPM** decoder (event-driven graph flooder + alternating trees + radix heap) scaling to distance $d \ge 17$.
- [ ] **TODO V2-5.4 (Hardware Calibration Benchmarks & Fault-Tolerant Resource Costing):** Implement Cross-Entropy Benchmarking (XEB) fidelity/speckle analysis and readout confusion-matrix mitigation feeding Section 9 hardware ingestion, plus a hierarchical fault-tolerant resource estimator (T-count / Toffoli / QROM / Trotter / magic-state factory & cultivation spacetime volume + cryostat heat budget) wired into `PhysicsBuildSuccessReport`.

---

## Track V2-6: Acausal Multiphysics Block Compiler & FMI Co-Sim (`ep-circuit`, `ep-mixed`, `ep-kernel`)

*Goal: Let users invent arbitrary continuous-time multiphysics blocks from raw conservation equations rather than fixed templates, and co-simulate them with external tools.*

- [ ] **TODO V2-6.1 (Acausal DAE Compiler — BLT Sorting, Pantelides Index Reduction & Tearing):** Upgrade the Component Invention Engine into an acausal differential-algebraic equation compiler supporting conservation connectors (`potential`/`flow`), Tarjan Block Lower Triangular (BLT) causalization, Pantelides structural index reduction with dummy derivatives, and algebraic-loop tearing.
- [ ] **TODO V2-6.2 (FMI 2.0 Co-Simulation Bridge & Native Desktop Sidecar Gate):** Support exporting/importing standard FMI 2.0 `modelDescription.xml` / co-simulation interfaces in `ep-kernel-cli` alongside an optional, SHA-256-sealed native verification sidecar runner (for locally installed open solvers) with strict WASM size enforcement (`<= 10 MiB`) in CI.

---

## Execution & Check-Off Protocol

1. Pick the next unchecked `- [ ]` TODO in order (starting with **TODO V2-1.1**).
2. Inspect existing Rust/TS files first (no blind edits, no guessed signatures).
3. Implement clean, modular, zero-warning code with comprehensive positive + fail-closed tests.
4. Run full local verification (`fmt`, `clippy -D warnings`, `wasm32`, `cargo test --locked`, WASM rebuild + zero-skip tests, `npm test`).
5. Flip `- [ ]` to `- [x]` in `docs/MASTER_PLAN_V2.md`, commit cleanly, push to `origin/main`, and verify **100% green GitHub Actions** before proceeding.