# Electrophysics Lab — Sovereign Master Plan v3 (Uncompromised Full-Stack Physics & Invention Platform)

> **Detailed Math/Physics Contracts (All 100 TODOs):** [docs/v3-specs/README.md](./v3-specs/README.md)
> **Status:** **Completed (100 / 100 Software & Computational TODOs)** — follows [`MASTER_PLAN_V2.md`](./MASTER_PLAN_V2.md) (`cf1c1b5`). Physical fabrication signoff (Tier 4 gate) remains explicitly `UNQUALIFIED_NO_GO`.
> **Mission:** Build a sovereign, uncompromising, pure-Rust + WebAssembly + 3D engineering platform across the entire physical computing stack where users have unrestricted freedom to invent, modify, stress-test, and export real hardware—with computational evidence driven as close as mathematically and physically possible to real-world hardware truth.
> **Scope & Honesty Boundary:** Covers every software, physics, numerical, compiler, layout, UX, uncertainty-quantification, formal-proof, and public-measurement-calibration capability required for real engineering depth across all 12 core sub-domains (organized into 13 tracks, **100 atomic TODOs**). Independent physical hardware fabrication/testing (Tier 4 qualification) remains explicitly gated as `UNQUALIFIED_NO_GO` until physical bench holdout measurements are ingested.

---

## 0. Non-Negotiable Sovereign Engineering Charter

1. **Zero Artificial Caps (No Binary Squeeze, No Shallow Shortcuts):**
   - **Remove the artificial 10 MiB WASM ceiling.** Never trade away compact semiconductor equations, 3D full-wave EM, formal synthesis, or high-scale QEC for an arbitrary megabyte target.
   - Native desktop (`ep-kernel`, `ep-kernel-cli`, desktop shell) runs **completely uncapped**: native multi-threading, SIMD vectorization, full compact device equations, full foundry rule decks, and large-scale sparse/FEM/quantum workloads bounded only by host hardware.
   - Browser `wasm32-unknown-unknown` remains supported with non-blocking size telemetry and optional per-lab module splitting—never restricting native solver fidelity.
2. **100% Sovereign First-Party Identity:**
   - Zero third-party software brand names in module names, UI surfaces, protocols, or architecture docs.
   - All interfaces target strictly **neutral open engineering standards** (SPICE netlists, Verilog-A, IEEE 1364 Verilog-2005, IEEE 1800 SystemVerilog, GDSII v6.0, LEF/DEF, Liberty `.lib`, IEEE 1481 SPEF, SDC, SDF, Gerber RS-274X/X2, Excellon, IPC-2581, STEP AP214/AP242, Touchstone `.sNp`, IBIS, ELF32/ELF64/DWARF, RISC-V ISA, Wishbone/AXI4, VCD, SMT-LIB2, BTOR2, OpenQASM 2/3, OpenPulse, `.dem`, FMI 2.0/3.0, SCPI, HDF5, JSON, CSV) and open physical semiconductor process nodes (SKY130A, GF180MCU, ASAP7).
3. **Zero Preset-Only Slop (Unrestricted Invention Everywhere):**
   - No solver or IPC endpoint may exist as a preset-only stub. Every engine accepts arbitrary user-authored specifications end-to-end from both the interactive 3D/2D workbench and `ep-kernel-cli`.
   - Never optimize for raw line count; optimize for exact first-principles equations, full standard coverage, numerical stability, and adversarial edge-case survival.
4. **Epistemic Honesty (Law 5) & Four-Tier Verification:**
   - Every output carries explicit provenance (`MODEL_PREDICTED_PRE_HARDWARE` vs. `HARDWARE_CALIBRATED` vs. `PHYSICALLY_QUALIFIED`), Wilson 95% confidence bounds, and unmodeled-risk disclosures.
   - Synthetic simulations or cross-solver checks never unlock `HARDWARE_CALIBRATED`; only SHA-256-sealed held-out physical measurement data passing strict calibration/holdout leakage checks may upgrade calibration status.
5. **Research -> Plan -> Build -> Verify Protocol (Every Single TODO):**
   - Before writing code: inspect exact files, define exact equations/invariants/failure modes, and plan modular crate boundaries.
   - Every TODO requires positive tests, fail-closed negative controls, and adversarial corner tests.
   - Every commit passes before flipping `- [ ]` to `- [x]`:
     - `cargo fmt --all -- --check`
     - `cargo clippy --workspace --all-targets -- -D warnings`
     - `cargo check -p ep-core --target wasm32-unknown-unknown` & `cargo check -p ep-kernel-wasm --target wasm32-unknown-unknown`
     - `cargo test --workspace --locked`
     - `node scripts/build-kernel-wasm.mjs` & `node scripts/run-wasm-tests.mjs` (zero-skip)
     - `node --test tests/master-plan-integrity.test.mjs` & **100% green GitHub Actions on `main`**.

---

## Vertical-First 4-Wave Execution Order

1. **Wave 1 (Tracks 0–1, `V3-001`–`V3-014`):** Unshackle native/WASM architecture, eliminate preset-only stubs, and finish unrestricted freeform 3D invention UX with live multi-scale solver handoff and 3D fault pinpointing.
2. **Wave 2 (Tracks 2, 4, 5, 7):** Deepen one complete production vertical first—open-PDK analog + digital HDL + hierarchical silicon signoff + authentic statistical PDK yield + high-layer PCB & closed-loop mixed-signal firmware.
3. **Wave 3 (Tracks 3, 6, 8, 9):** Expand to 3D full-wave Maxwell EM/eigenmodes/FDTD, Linux-capable RISC-V SoC + lockstep verification, non-Markovian/EPR-coupled QPU physics, high-throughput QEC decoders, and compiled FT algorithms.
4. **Wave 4 (Tracks 10–12):** Complete acausal multiphysics/FMI 3.0, lab-measurement ingestion & public real-hardware calibration benchmarks, authentic yield optimization, 100k+ polygon viewport scaling, and Version 1.0 audit.

---

## Track 0: Uncapped Native Architecture, Compute Core & Arbitrary-Input IPC (`ep-core`, `ep-kernel`)

*(Full math/physics spec: [TRACK_00_ARCHITECTURE_IPC.md](./v3-specs/TRACK_00_ARCHITECTURE_IPC.md))*

- [x] **TODO V3-001 (Remove 10 MiB WASM Hard Failure & Establish Uncapped Native / Telemetry WASM Build):** Replace the hard 10 MiB size failure in `scripts/build-kernel-wasm.mjs` and `.github/workflows/v4-rust-kernel.yml` with non-blocking bundle telemetry, document uncapped desktop vs. modular browser architecture in `docs/ARCHITECTURE.md`, and verify full CI pass.
- [x] **TODO V3-002 (Tiered Execution Profiles & Uncapped Desktop Admission):** Upgrade `ep-core::admission` with explicit `ExecutionProfile::{BrowserInteractive, NativeDesktop, NativeSignoff}` so desktop solvers scale beyond 64-node MNA, 128x128 thermal, and 6-qubit limits while maintaining fail-closed OOM and NaN/Inf guards.
- [x] **TODO V3-003 (Native Parallel Compute & SIMD Math Core):** Add `ep-core::compute` providing deterministic parallel task execution, cache-aligned SIMD real/complex vector kernels, and tiled dense/sparse matrix primitives shared across circuit, EM, thermal, and quantum crates.
- [x] **TODO V3-004 (Eliminate All 11 Preset-Only V2 IPC Endpoints):** Upgrade `RtlCompile`, `AccelPipeline`, `BusFabricDebug`, `PnsRoute`, `DrcConstraints`, `QuantumTranspile`, `QuantumTrajectory`, `QecDemDecode`, `QuantumCalibrationFt`, `AcausalDaeCompile`, and `FmiCoSim` in `crates/ep-kernel/src/live.rs` to accept full user-authored inputs alongside optional starter templates, with fail-closed validation.
- [x] **TODO V3-005 (Streaming Binary Telemetry & Cancelable Long-Running Job Protocol):** Add progressive convergence streaming, partial waveform chunking, cancellation tokens, and deterministic checkpoint/resume to `ep-kernel` IPC and `ep-kernel-cli`.
- [x] **TODO V3-006 (Sovereign Naming & Open-Standards Hygiene Audit):** Audit `ep-kernel` public schemas, UI labels, and active docs to enforce 100% first-party Electrophysics Lab terminology and neutral open-standard citations.

---

## Track 1: Unrestricted Freeform 3D/2D Invention UX & Multi-Scale Closure (`apps/electrophysics-3d`, `ep-kernel`)

*(Full math/physics spec: [TRACK_01_FREEFORM_UX_MULTISCALE.md](./v3-specs/TRACK_01_FREEFORM_UX_MULTISCALE.md))*

- [x] **TODO V3-007 (Unrestricted Freeform Placement, Pin Wiring & Bus Routing Across All Studios):** Replace fixed starter-catalog constraints in `freeformScratchpadModel.mjs` with unrestricted component creation, arbitrary multi-pin wiring, named bus bundling, parametric property editing, and full undo/redo across Silicon, Logic, SoC, Board, Quantum, and Multiphysics studios.
- [x] **TODO V3-008 (User-Defined Hierarchical Subcircuits & Reusable Custom Macros):** Allow users to package any arbitrary user-built circuit, logic block, acausal equation block, layout cell, or quantum subroutine into a reusable hierarchical component with auto-generated ports, symbol, and 3D enclosure.
- [x] **TODO V3-009 (Wire Every V2 & V3 Kernel Engine into Interactive Workbench Panels):** Connect all 11 previously unwired V2 engines plus new V3 engines to live interactive editors in `apps/electrophysics-3d` (raw HDL, SPICE, acausal equations, QEC circuit / `.dem`, OpenQASM, PCB rules, FMI co-sim)—zero dead backend endpoints.
- [x] **TODO V3-010 (Live Hierarchical Multi-Scale Net/Port Graph & Bidirectional Solver Handoff):** Replace the hardcoded `NET_MAPPING_TABLE` in `multiScaleDrilldownModel.mjs` with a live hierarchical connectivity graph bridging `System <-> PCB <-> Package <-> Silicon Die / QPU <-> Device / Gate` that propagates real boundary voltages, currents, impedances, heat fluxes, and timings.
- [x] **TODO V3-011 (Bidirectional 2D Schematic, 3D Geometry & Physical Mask Synchronization):** Keep schematic capture, 3D scene meshes, PCB copper layers, and silicon mask polygons live-synchronized with real-time ERC, ratsnest guides, and interactive waveform/field probes.
- [x] **TODO V3-012 (Live Digital Hazard/Glitch/Oscillation Visualizer & Interactive Truth-Table/FSM Synthesizer):** Upgrade Logic Studio with real-time propagation-hazard, race, and oscillation detection, interactive truth-table / Quine-McCluskey / Karnaugh synthesis, and visual FSM-to-gate/HDL compilation.
- [x] **TODO V3-013 (One-Click Multi-Domain Stress Campaign & 3D Fault Pinpointing):** Wire one-click PVT/thermal/SOA/EM/SI-PI/timing/QEC stress sweeps directly into `ep-kernel` and `PhysicsBuildSuccessReport`, pinpointing exact failing components/nets in 3D with live Wilson 95% CIs, `ValidationTier` badges, and unmodeled-risk disclosures.
- [x] **TODO V3-014 (Deterministic `.eplab` Project Archive, Structural Diff & Evidence Dossier Export):** Upgrade project serialization to bundle user schematics, layouts, equations, solver configs, and cryptographic simulation receipts with deterministic replay and side-by-side design diffing.

---

## Track 2: Sovereign Verilog-A Compiler, Compact Semiconductor Physics, 2D TCAD & Stiff/RF SPICE (`ep-circuit`)

*(Full math/physics spec: [TRACK_02_VERILOGA_COMPACT_SPICE_TCAD.md](./v3-specs/TRACK_02_VERILOGA_COMPACT_SPICE_TCAD.md))*

- [x] **TODO V3-015 (Sovereign Verilog-A Frontend & Analytical-Jacobian Compiler):** Build `ep-circuit::va_compiler` parsing standard Verilog-A compact-model modules (disciplines, analog blocks, `I(a,b) <+`, `ddt()`, `idt()`, noise sources, `$temperature`, `$vt`) into compiled native evaluators with exact reverse/forward-mode automatic differentiation for Jacobian stamps.
- [x] **TODO V3-016 (Full Analytical Bulk-Planar MOSFET Compact Model — BSIM4-Class):** Implement complete analytical short-channel bulk MOSFET physics (surface potential, DIBL, velocity saturation, mobility degradation, gate tunneling, GIDL, Ward-Dutton charge conservation, flicker + thermal noise, temperature scaling) replacing 2D lookup-table interpolation.
- [x] **TODO V3-017 (Multi-Gate FinFET/GAA & Surface-Potential MOSFET Models — BSIM-CMG & PSP-Class):** Implement multi-gate FinFET/GAA and surface-potential compact device models unlocking full ASAP7 7nm and advanced-node simulation without lookup-table refusals.
- [x] **TODO V3-018 (Complete Analog/Power/Emerging Device Library):** Implement full Gummel-Poon / VBIC / HICUM bipolar transistors, JFET, MESFET, power VDMOS with body diode & nonlinear Coss/Crss, Schottky/Zener/PIN/varactor diodes, and physical memristor/ReRAM/ferroelectric models.
- [x] **TODO V3-019 (Complete SKY130A 29-Device-Family & GF180MCU Foundry Model Coverage):** Model all 29 SKY130A device families (LVT/HVT, 5V/20V high-voltage, native/zero-Vt, ESD clamps, vertical/lateral BJTs, MIM/VPP/varactor capacitors, poly/diff/well resistors, SONOS/SRAM devices) and GF180MCU primitives with exact four-terminal SOA enforcement.
- [x] **TODO V3-020 (High-Scale Parallel Supernodal Sparse LU & Krylov-ILU Linear Solver):** Upgrade `ep-circuit::sparse` with nested-dissection / AMD fill-reducing ordering, supernodal sparse LU, symbolic-factorization reuse across Newton steps, and GMRES/BiCGSTAB + ILU preconditioning scaling cleanly to 100,000+ nonlinear nodes.
- [x] **TODO V3-021 (Industrial Stiff DC Homotopy & Continuation Solver):** Harden nonlinear DC convergence with adaptive pseudo-transient continuation, dynamic source/Gmin/temperature stepping, junction/channel voltage limiting, and predictor-corrector arc-length homotopy for snapback, latch-up, and bistable circuits.
- [x] **TODO V3-022 (Adaptive High-Order Stiff DAE Transient Integrator — BDF-1..5 & TR-BDF2):** Upgrade `ep-circuit::transient` to variable-order BDF-1..5 + TR-BDF2 with local truncation error step control, exact breakpoint queuing, zero-crossing event detection, charge/flux conservation telemetry, and stiff switching/inductive stability.
- [x] **TODO V3-023 (Multi-Tone Harmonic Balance, Shooting-Newton PSS & Periodic Noise RF Engine):** Extend `harmonic_balance.rs` to multi-tone intermodulation (IIP3/OIP3, mixers, autonomous oscillators with frequency as unknown), time-domain Shooting-Newton PSS, Periodic AC (PAC), Periodic Transfer Function (PXF), and cyclostationary phase noise.
- [x] **TODO V3-024 (2D Semiconductor Drift-Diffusion TCAD PDE Solver & Adjoint Sensitivity):** Implement a 2D finite-volume semiconductor device PDE solver (coupled Poisson + electron/hole continuity with Scharfetter-Gummel discretization, Shockley-Read-Hall/Auger recombination, impact ionization) for inventing custom semiconductor structures, plus DC/AC/transient adjoint sensitivity analysis.

---

## Track 3: 3D Full-Wave Electromagnetics, Thermal & Structural Multiphysics (`ep-em`, `ep-thermal`, `ep-packager`)

*(Full math/physics spec: [TRACK_03_FULLWAVE_EM_THERMAL_CRYO.md](./v3-specs/TRACK_03_FULLWAVE_EM_THERMAL_CRYO.md))*

- [x] **TODO V3-025 (Unstructured 2D/3D Conforming Mesh Generator & Adaptive Refinement):** Build a clean-room constrained Delaunay 2D triangular & 3D tetrahedral mesher with conductor skin-depth boundary layers, multi-material dielectric interfaces, and error-driven adaptive h-refinement.
- [x] **TODO V3-026 (3D Frequency-Domain Curl-Curl Full-Wave Maxwell Vector FEM):** Implement Nedelec H(curl) edge-element vector FEM solving $\nabla \times (\mu_r^{-1} \nabla \times \mathbf{E}) - k_0^2 \varepsilon_r \mathbf{E} = -j\omega\mu_0 \mathbf{J}$ with PML absorbing boundaries, surface-impedance conductors, and wave/lumped excitation ports.
- [x] **TODO V3-027 (3D Electromagnetic Eigenmode Solver):** Implement shift-invert Krylov/Arnoldi generalized eigensolving on the curl-curl FEM system to compute resonant frequencies, unloaded/loaded $Q$ factors, field distributions, and parasitic package/box modes.
- [x] **TODO V3-028 (Full-Wave Multi-Port S/Y/Z Extraction & Passivity-Enforced Circuit Macromodels):** Extract broadband Touchstone `.sNp` matrices from 3D FEM, apply rational vector fitting with guaranteed passivity/causality enforcement, and stamp directly into `ep-circuit` transient MNA.
- [x] **TODO V3-029 (3D Transient FDTD Maxwell Solver & Broadband EMI/Radiation Engine):** Implement Yee-grid 3D FDTD with convolutional PML (CPML), dispersive Debye/Lorentz media, near-field-to-far-field radiation patterns, and PCB/enclosure EMI shielding analysis.
- [x] **TODO V3-030 (3D Coupled Electro-Thermal-Mechanical FEM):** Extend `ep-thermal` and `ep-packager` to 3D anisotropic heat transfer (conduction, natural/forced convection, Stefan-Boltzmann radiation) coupled to linear/thermo-elastic structural stress, CTE mismatch warpage, and solder-joint fatigue life.
- [x] **TODO V3-031 (Silicon & Interconnect Wear-Out Reliability Physics):** Model mission-profile aging physics: Black's equation electromigration voiding, time-dependent dielectric breakdown (TDDB), NBTI/PBTI and hot-carrier injection (HCI) threshold drift, feeding directly into lifetime `PhysicsBuildSuccessReport`.
- [x] **TODO V3-032 (Multi-Stage Cryogenic Thermal, Coax Noise & Kinetic Inductance Engine):** Upgrade `ep-thermal::cryo` with full 300K -> 50K -> 4K -> 1K -> 15mK dilution-refrigerator cooling curves, coaxial thermal-photon/Johnson-Nyquist noise propagation, superconducting BCS surface impedance, and kinetic inductance extraction.

---

## Track 4: Production Digital HDL Compiler, Synthesis & Formal Verification (`ep-logic`)

*(Full math/physics spec: [TRACK_04_HDL_SYNTHESIS_STA_FORMAL.md](./v3-specs/TRACK_04_HDL_SYNTHESIS_STA_FORMAL.md))*

- [x] **TODO V3-033 (Full IEEE 1364 Verilog-2005 & Synthesizable IEEE 1800 SystemVerilog Frontend):** Support full hierarchical modules, parameterized `generate` loops/conditionals, packages, `typedef`/`struct`/`enum`, interfaces, `always_ff`/`always_comb`/`always_latch`, signed arithmetic, functions/tasks, and multi-dimensional memories.
- [x] **TODO V3-034 (Word-Level RTL Intermediate Representation & High-Level Optimization Passes):** Upgrade `rtl_ir.rs` with SSA-style word-level IR, constant folding, algebraic/arithmetic sharing, mux-tree simplification, finite-state-machine extraction & state encoding, and multi-port RAM/ROM inference.
- [x] **TODO V3-035 (Industrial AIG/MIG Logic Synthesis & Delay/Area-Driven Technology Mapping):** Upgrade `aig_mapper.rs` with structural hashing, k-feasible cut enumeration, DAG-aware rewriting/refactoring/balancing, observability don't-care optimization, and area/timing-driven mapping onto arbitrary Liberty `.lib` standard-cell libraries.
- [x] **TODO V3-036 (Multi-Radix & Custom-Algebra Logic Synthesis Engine):** Extend synthesis to arbitrary radix-R (ternary, quaternary Q4, custom multi-valued algebras) with prime-implicant minimization, multi-threshold pass-transistor/CMOS cell mapping, and noise-margin verification.
- [x] **TODO V3-037 (Compiled High-Speed 4-State/7-State Event & Cycle HDL Simulator):** Build a compiled-IR digital simulator supporting IEEE 4-state (`0/1/X/Z`) and 7-state drive-strength resolution, SDF back-annotated gate-level timing simulation, assertion checking, and VCD/FST waveform export.
- [x] **TODO V3-038 (Multi-Corner Multi-Mode Static Timing Analysis Engine):** Upgrade `ep-logic` STA with full Liberty NLDM & CCS table interpolation, Arnoldi/D2M RC interconnect delay from IEEE 1481 `.spef`, full SDC constraint parsing (generated clocks, false/multicycle paths, clock uncertainty), OCV/AOCV derating, and clock-domain-crossing (CDC) structural checks.
- [x] **TODO V3-039 (Native CDCL SAT & SMT-LIB2/BTOR2 Formal Verification Engine):** Implement a clean-room CDCL SAT solver (watched literals, conflict-driven clause learning, VSIDS, restarts) driving combinational equivalence checking (CEC), sequential bounded model checking (BMC), k-induction, and minimal counterexample waveform generation.
- [x] **TODO V3-040 (Real Multi-Thousand-Gate Open-RTL Regression Suite):** Validate the entire Track 4 compiler/synthesis/STA/formal stack against real complex open-RTL cores (multipliers, cryptographic AES/SHA cores, UART/SPI/USB-CDC controllers, full 32-bit RISC-V processors) with zero-error equivalence proofs.

---

## Track 5: Foundry Silicon Physical Implementation, Hierarchical Signoff & Statistical PDK (`ep-chip`, `ep-kernel`)

*(Full math/physics spec: [TRACK_05_SILICON_PNR_SIGNOFF_PDK.md](./v3-specs/TRACK_05_SILICON_PNR_SIGNOFF_PDK.md))*

- [x] **TODO V3-041 (Complete SKY130A & GF180MCU Foundry Physical Rule Deck — 1,700+ Rules):** Ingest and execute the full geometric DRC rule suite (all front-end & back-end layers, minimum width/spacing/enclosure/area/notch, metal density & slotting, latch-up well-tap spacing, cumulative antenna ratios with diode bonus, HV/ESD clearances) with exact polygon violation markers.
- [x] **TODO V3-042 (Hierarchical Floorplanning, Macro Placement, IO Ring & PDN IR-Drop Signoff):** Build floorplan/macro/IO placement and multi-layer power delivery network (PDN) stripe/via-pillar synthesis coupled to resistive-mesh static & dynamic IR-drop and electromigration signoff.
- [x] **TODO V3-043 (Analytical Global Placement, Legalization & Zero-Skew Clock Tree Synthesis):** Implement electrostatic/quadratic analytical global placement with density smoothing, Tetris/Abacus row legalization, timing-driven detailed placement, and balanced H-tree / DME zero-skew clock tree synthesis (CTS).
- [x] **TODO V3-044 (Multi-Layer Track-Based Global & Rip-Up-and-Reroute Detailed ASIC Router):** Upgrade routing across `li1`–`met5` with congestion-aware global routing, track assignment, DRC-aware detailed rip-up-and-reroute, double-cut via promotion, crosstalk-shielded routing, and automatic antenna-diode insertion.
- [x] **TODO V3-045 (Iterative Physical Timing Closure & Buffering Optimizer):** Close setup/hold/slew/capacitance violations post-CTS and post-route via gate upsizing/downsizing, repeater buffer insertion, pin swapping, and hold-buffer padding across all PVT corners.
- [x] **TODO V3-046 (Hierarchical Layout-to-Netlist Extraction & Graph-Isomorphism LVS):** Upgrade `lvs.rs` to recognize every foundry primitive (MOSFETs, BJTs, resistors, capacitors, diodes), handle parallel/series merging, fingered devices, symmetric pins, hierarchical subcells, and pinpoint exact net/device/property mismatches.
- [x] **TODO V3-047 (Layer-Accurate 2.5D/3D Parasitic RC Extraction & Multi-Corner SPEF/SPICE Export):** Upgrade `rcx.rs` with 2.5D/3D overlap, fringe, and lateral coupling capacitance plus via/sheet resistance extraction emitting IEEE 1481 `.spef` and back-annotated SPICE netlists across min/nom/max corners.
- [x] **TODO V3-048 (Full Hierarchical 8-bit, 16-bit & 32-bit Silicon Signoff Closure):** Close the open hierarchical ALU gap in `docs/VERIFICATION_STATUS.md`: compile, place, route, and independently verify full 8-bit, 16-bit, and 32-bit hierarchical ALUs and multi-macro blocks with DRC=0, clean root-level LVS, RCX+STA+IR-drop closure, and lossless binary GDSII v6.0 + LEF/DEF round-trip.
- [x] **TODO V3-049 (Authentic Statistical PDK Process + Mismatch Monte Carlo Campaign):** Implement correlated die-to-die process + Pelgrom local-mismatch parameter sampling (`mc_mm_switch` semantics) and execute reproducible **4,000+ primitive & 2,400+ hierarchical ALU** campaigns plus importance sampling for high-sigma SRAM/logic tails, reporting Wilson 95% CIs and honest attribution.

---

## Track 6: Silicon-Proven Compute Architectures, SoC Fabric & Verification (`ep-chip`, `ep-avr`)

*(Full math/physics spec: [TRACK_06_SOC_COMPUTE_VERIFICATION.md](./v3-specs/TRACK_06_SOC_COMPUTE_VERIFICATION.md))*

- [x] **TODO V3-050 (Composable SoC Interconnect Fabric & Automated CSR/Memory-Map Generator):** Build a declarative SoC composer generating Wishbone, AXI4/AXI4-Lite, and cache-coherent crossbar/NoC fabrics with automated CSR register banks, DMA engines, interrupt controllers, and clock/reset domain bridges.
- [x] **TODO V3-051 (Linux/RTOS-Capable RV32IMAC & RV64GC Processor Core with MMU & Caches):** Upgrade `ep-chip::cpu` to full privileged M/S/U modes, Sv32/Sv39 virtual memory (TLB + hardware page-table walker), coherent L1/L2 caches, branch prediction, PMP, CLINT/PLIC, and ELF32/ELF64 + DWARF + remote debug protocol support.
- [x] **TODO V3-052 (Synthesizable HDL Generator for Custom-Invented ISAs & Accelerators):** Compile user-defined custom instructions, pipelines, and systolic arrays directly into clean synthesizable Verilog-2005/SystemVerilog feeding Track 4/5 physical silicon signoff.
- [x] **TODO V3-053 (Cycle-Accurate SIMT GPU & Tensor-Matrix Microarchitecture Engine):** Deepen `ep-chip::gpu` and `tpu` with warp scheduling, SIMT divergence/reconvergence stack, banked shared memory with conflict modeling, coalescing LSU, FP16/BF16/FP32/INT8 tensor units, and roofline/timeline performance profiling.
- [x] **TODO V3-054 (Lockstep Architectural Verification, RVFI Monitor & Functional Coverage Suite):** Build a golden ISA reference model running in lockstep against cycle-accurate/RTL processor execution via RVFI retirement checks, paired with a constrained-random instruction stream generator and CSR/PMP/trap functional coverage tracker.
- [x] **TODO V3-055 (Expanded Cycle-Accurate Embedded MCU Family & Real Peripheral Fidelity):** Harden 8-bit AVR (`ep-avr`) and add 32-bit embedded MCU cores (timers, PWM, DMA, ADC/DAC, UART, SPI, I2C, CAN, watchdog, programmable IO state machines) running real compiled ELF/Intel-HEX firmware.
- [x] **TODO V3-056 (FPGA Prototyping Export & Virtual Host-Bridge Logic Analyzer):** Generate synthesizable top-level wrappers, pin/timing constraint files, and a virtual host bridge (UART/SPI/register peek-poke/internal logic-analyzer capture) for prototyping invented SoCs on physical FPGA boards.
- [x] **TODO V3-057 (Whole-SoC Workload-Driven Dynamic Power, DVFS & Thermal Reliability Co-Sim):** Couple real compiled firmware/ML benchmark execution directly to switching-activity power grids, DVFS governors, 3D transient die heating, and thermal-throttling feedback.

---

## Track 7: High-Speed PCB Layout, Signal/Power Integrity & Manufacturing DFM (`ep-pcb`, `ep-packager`, `ep-mixed`)

*(Full math/physics spec: [TRACK_07_PCB_SIPI_PACKAGE_MIXED.md](./v3-specs/TRACK_07_PCB_SIPI_PACKAGE_MIXED.md))*

- [x] **TODO V3-058 (High-Layer 2L–16L+ Stackup, Dispersive Dielectrics & Via-Span Modeling):** Support arbitrary multi-layer PCB stackups with Djordjevic-Sarkar dispersive dielectrics, Huray/Hammerstad copper roughness, blind/buried/microvia definitions, back-drilled stubs, and single/differential impedance synthesis.
- [x] **TODO V3-059 (Interactive Push-and-Shove, Diff-Pair Phase Tuning & Multi-Net Autorouter):** Upgrade `pns_router.rs` to full obstacle push-and-shove, walkaround, differential-pair coupled routing with intra-pair phase tuning, meander length-matching, teardrops, via stitching, and rip-up-and-reroute global autorouting.
- [x] **TODO V3-060 (Comprehensive PCB Constraint DRC & Manufacturing DFM Signoff Engine):** Enforce net-class clearances, high-voltage IPC-2221 creepage/clearance, differential-pair rules, acid traps, copper slivers, minimum annular rings, solder-mask web bridges, silkscreen-over-pad, drill-to-copper, and trace ampacity/fusing checks.
- [x] **TODO V3-061 (Coupled Multi-Aggressor Signal Integrity, IBIS Buffers & Eye-Diagram/BER Engine):** Extract frequency-dependent coupled RLGC/S-parameters from Track 3 EM, model nonlinear IBIS driver/receiver buffers, compute FEXT/NEXT crosstalk, TDR impedance reflections, and statistical eye-diagram / bathtub BER margins.
- [x] **TODO V3-062 (Power Integrity & PDN Target-Impedance Optimization Engine):** Solve multi-plane DC IR-drop, current-density, and via thermal stress alongside AC PDN impedance $Z(f)$ sweeps with automated multi-value decoupling capacitor (ESL/ESR/mounting-inductance) placement optimization.
- [x] **TODO V3-063 (IC Package & 2.5D Interposer Co-Design — `ep-packager`):** Model BGA, QFN, WLCSP, wirebond, flip-chip bump, and 2.5D silicon interposer RLGC parasitics, coupling silicon die pads cleanly to PCB breakout traces for full chip-package-board SI/PI/thermal signoff.
- [x] **TODO V3-064 (Complete Open CAD Interchange & Production Fab Package Exporter):** Support lossless bidirectional open S-expression schematic/PCB interchange, Gerber X2/RS-274X, Excellon drill, IPC-2581 manufacturing packages, pick-and-place, BOM, and STEP AP214/AP242 3D mechanical assemblies.
- [x] **TODO V3-065 (Closed-Loop Mixed-Signal Firmware–Power-Electronics–Thermal Co-Simulation):** Close the full `ep-avr`/`ep-chip` <-> `ep-circuit` <-> `ep-pcb` <-> `ep-thermal` feedback loop (MCU PWM -> MOSFET gate driver -> nonlinear inductive power stage -> copper/die self-heating -> sense amplifier -> ADC -> firmware control ISR) with exact secant event rollback.

---

## Track 8: Physical Quantum Hardware, Open-System Dynamics & Control Electronics (`ep-quantum`)

*(Full math/physics spec: [TRACK_08_QUANTUM_HARDWARE_DYNAMICS.md](./v3-specs/TRACK_08_QUANTUM_HARDWARE_DYNAMICS.md))*

- [x] **TODO V3-066 (General Multi-Modality Quantum Hamiltonian & Operator Algebra Engine):** Build a sparse CSR/DIA/dense quantum operator core supporting arbitrary composite Hilbert spaces (superconducting transmon/fluxonium/SNAIL/tunable coupler charge-basis diagonalization, trapped-ion spin-boson modes, neutral-atom Rydberg arrays, photonic Fock/Gaussian modes, semiconductor spin qubits).
- [x] **TODO V3-067 (High-Order Adaptive Open-System Solvers, Steady-State & Correlation Spectra):** Upgrade `ep-quantum` with adaptive Tsit5/Vern7/Vern9 ODE integrators, Krylov subspace time evolution, sparse Liouvillian steady-state solvers, and two-time correlation / emission-spectrum calculators.
- [x] **TODO V3-068 (Non-Markovian, Strong-Drive & Stochastic Quantum Bath Physics):** Implement Bloch-Redfield master equations with arbitrary bath spectral densities, Floquet-Markov periodic-drive dissipation, Hierarchical Equations of Motion (HEOM) for non-Markovian bosonic/fermionic baths, $1/f$ flux noise + TLS defect fluctuators, and Rouchon/Ito-Taylor stochastic quantum trajectories.
- [x] **TODO V3-069 (Parametric Multi-Qubit QPU Chip Layout & 3D Full-Wave EM Quantization):** Expand `qpu_design.rs` to multi-qubit superconducting chip layouts (transmon/fluxonium/coupler/CPW/airbridge/flip-chip/launchpads -> GDSII + DRC) coupled directly to Track 3 3D Maxwell eigenmodes for Energy Participation Ratio (EPR) and Lumped Oscillator Model (LOM) extraction of dressed frequencies, $\chi$, $g$, Purcell $T_1$, ZZ crosstalk, and package modes.
- [x] **TODO V3-070 (Gradient-Based Optimal Quantum Pulse Control & Leakage Suppression):** Implement GRAPE and CRAB optimal-control pulse synthesis with hardware bandwidth/amplitude constraints, DRAG/adiabatic CZ/iSWAP/cross-resonance gate compilation, and multi-parameter robustness optimization.
- [x] **TODO V3-071 (RF Control Electronics, Multiplexed Readout DSP & Feedback Latency Physics):** Model room-temperature-to-cryo control hardware: DAC/ADC quantization & INL/DNL, AWG reconstruction filtering & pre-distortion, IQ mixer imbalance/LO leakage/intermodulation spurs, polyphase filter-bank multiplexed readout demodulation, and real-time FPGA feedback pipeline latency/jitter.
- [x] **TODO V3-072 (Full Hardware Characterization & Calibration Protocol Suite):** Implement automated simulation & data-analysis pipelines for Rabi, Ramsey $T_2^*$, Hahn/CPMG echo, $T_1$, single/2-qubit randomized benchmarking, parallel & 2-qubit XEB fidelity + speckle purity, state/process/gate-set tomography, and correlated readout confusion-matrix mitigation.
- [x] **TODO V3-073 (Bottom-Up Physical Pulse-to-Circuit Noise Channel Extractor):** Compile exact multi-level pulse-simulation superoperators into Pauli Transfer Matrices (PTM), separating coherent over-rotation, depolarizing, dephasing, leakage-to-`|2>`, and heralded erasure channels directly into circuit/QEC simulators.
- [x] **TODO V3-074 (End-to-End Cryogenic QPU Electro-Thermal-EM Yield Signoff):** Couple multi-qubit layout fabrication tolerances, 3D EM spread, cryogenic heat load, thermal photons, and extracted gate error rates directly into `PhysicsBuildSuccessReport` (`LabScope::Quantum`).

---

## Track 9: Quantum Compilation, High-Throughput Simulation, QEC & Fault-Tolerant Architecture (`ep-quantum`)

*(Full math/physics spec: [TRACK_09_QUANTUM_COMPILER_QEC_FT.md](./v3-specs/TRACK_09_QUANTUM_COMPILER_QEC_FT.md))*

- [x] **TODO V3-075 (Sovereign Quantum Circuit IR, Symbolic Parameters & Dynamic Control Flow):** Build a unified DAG/block quantum IR supporting symbolic parameter expressions, mid-circuit measurement, classical bit/register expressions, dynamic branching/loops, and lossless OpenQASM 2/3 & OpenPulse round-trip.
- [x] **TODO V3-076 (Hardware-Aware Quantum Layout, Routing & Exact Unitary Synthesis):** Upgrade `dag_transpiler.rs` with VF2 exact subgraph-isomorphism layout, noise-aware SABRE routing, KAK 2-qubit Weyl-chamber synthesis, optimal 1-qubit Euler fusion, Clifford/Clifford+T & Ross-Selinger discrete synthesis, and Solovay-Kitaev decomposition.
- [x] **TODO V3-077 (High-Performance SIMD/Parallel Statevector & Hybrid Schrödinger-Feynman Engine):** Accelerate `trajectory_sim.rs` with 2Q–6Q multi-qubit gate fusion, cache-blocked native SIMD + multi-threaded kernels, GPU compute offload option, and hybrid Schrödinger-Feynman circuit slicing scaling beyond 30+ qubits.
- [x] **TODO V3-078 (Tensor-Network MPS / PEPO Quantum Simulator with Truncation Error Bounds):** Upgrade `mps.rs` with optimal contraction-path finding, SVD/QR canonicalization, two-site TEBD/MPO evolution, and explicit truncation-fidelity tracking scaling to 50+ low-entanglement qubits.
- [x] **TODO V3-079 (Bit-Packed SIMD Stabilizer Tableau & Pauli-Frame QEC Engine):** Upgrade `qec.rs` and `dem_blossom.rs` with 256/512-bit SIMD shot-parallel Pauli-frame propagation and full QEC circuit grammar (`REPEAT` blocks, multi-qubit `MPP`, correlated/heralded errors, sweep bits) achieving millions-of-shots/sec throughput on desktop.
- [x] **TODO V3-080 (Production Sparse Blossom, Union-Find & BP+OSD QEC Decoder Suite):** Upgrade `dem_blossom.rs` with a radix-heap event queue, flooder/matcher separation, correlated & negative-weight edge support, scaling cleanly to $d \ge 50$ surface codes, plus Union-Find and BP+OSD decoders for color and qLDPC codes.
- [x] **TODO V3-081 (Interactive Spacetime QEC Visualizer & Lattice-Surgery Compiler):** Build a spacetime detector-slice / error-mechanism inspector, automatic circuit-distance & hook-error verifier, and ZX-calculus / Pauli-based lattice-surgery compiler.
- [x] **TODO V3-082 (Compiled Fault-Tolerant Subroutine Graph & Fermionic Hamiltonian Costing):** Replace formula-only FT resource estimates with a typed composable subroutine compiler (quantum adders/multipliers, unary-iteration/select-swap QROM, QSVT, Jordan-Wigner/Bravyi-Kitaev & double-factorized/THC fermionic chemistry Hamiltonians) counting actual compiled Clifford/T/Toffoli/ancilla resources with small-instance simulation verification.
- [x] **TODO V3-083 (Joint Physical-to-Logical Fault-Tolerant Architecture Optimizer):** Optimize physical qubit layout, code distance, magic-state cultivation vs. distillation factory geometry, decoder latency budget, cryostat footprint, and algorithm wall-clock time under joint physical constraints.

---

## Track 10: Sovereign Acausal Multiphysics Language, Symbolic DAE Compiler & Co-Simulation (`ep-circuit`, `ep-mixed`, `ep-kernel`)

*(Full math/physics spec: [TRACK_10_ACAUSAL_DAE_FMI_FLOWS.md](./v3-specs/TRACK_10_ACAUSAL_DAE_FMI_FLOWS.md))*

- [x] **TODO V3-084 (Sovereign Acausal Multiphysics Modeling Language & Unit-Checked Connectors):** Expand `acausal_dae.rs` into a full hierarchical acausal block language supporting vector/array equations, 7 conservation connector domains (electrical, thermal, translational, rotational, hydraulic, magnetic, optical), automatic SI dimensional verification, and hybrid discrete-continuous events (`when`/`reinit`).
- [x] **TODO V3-085 (Scalable Symbolic DAE Compilation — Alias Elimination, Dynamic Dummy Derivatives & Sparse Jacobian Codegen):** Upgrade Pantelides/BLT/tearing compilation with symbolic alias elimination, dynamic dummy-derivative state pivoting (avoiding runtime coordinate singularities), minimum-feedback-set tearing, and sparse analytical Jacobian assembly.
- [x] **TODO V3-086 (Stiff Hybrid DAE & Consistent Initialization Runtime — Variable-Order BDF & Radau IIA):** Upgrade the DAE runtime with implicit Radau IIA and variable-order BDF solvers, nonlinear consistent initialization for Index-1/2/3 systems, and exact root-finding event iteration.
- [x] **TODO V3-087 (Full FMI 2.0 & FMI 3.0 Co-Simulation + Model Exchange Bridge):** Extend `fmi_cosim.rs` to full FMI 2.0 and FMI 3.0 XML/runtime support (Model Exchange + Co-Simulation, multi-FMU Jacobian-assisted Gauss-Seidel/Jacobi master with rollback and variable communication step sizes).
- [x] **TODO V3-088 (Resumable Multi-Domain Flow & Artifact-Caching Engine):** Build a typed DAG step/state/metrics workflow orchestrator in `ep-kernel` spanning all 6 labs with SHA-256 artifact caching, automatic metric-regression diffing, and reproducible batch sweeps.
- [x] **TODO V3-089 (Hardened SHA-256-Sealed Local Verification Adapter Framework):** Generalize `sidecar_gate.rs` so desktop users can optionally attach SHA-256-sealed locally installed open-source verification binaries over standard interchange files (SPICE, GDSII, Verilog, Touchstone, FMI) for independent cross-checks without any runtime dependency or vendor lock-in.

---

## Track 11: Real-World Calibration Pipelines, Lab Data Ingestion & Authentic UQ/Optimization (`ep-core`, `ep-kernel`)

*(Full math/physics spec: [TRACK_11_CALIBRATION_UQ_OPTIMIZATION.md](./v3-specs/TRACK_11_CALIBRATION_UQ_OPTIMIZATION.md))*

- [x] **TODO V3-090 (Universal Lab-Measurement & Open Instrument Data Importers):** Extend `hardware_ingestion.rs` with fail-closed parsers for Touchstone `.s1p`/`.s2p`/`.s4p` VNA measurements, wafer PCM `.mdm`/CSV curves, oscilloscope waveforms, logic-analyzer captures, SCPI live-instrument capture streams, and QPU shot/XEB calibration logs.
- [x] **TODO V3-091 (Bayesian & Constrained Nonlinear Parameter Identification Engine):** Fit physical model parameters strictly on calibration splits (Levenberg-Marquardt + MCMC/Laplace posterior covariance), propagate calibrated parameter uncertainty into held-out prediction intervals, and refuse overfitting fail-closed.
- [x] **TODO V3-092 (Public Real-Hardware Calibration Benchmark Suite & Honest Residual Scorecards):** Pin publicly archived real physical datasets (open-foundry wafer IV/CV specimens, published VNA microstrip/resonator `.s2p` measurements, public superconducting QPU XEB & QEC shot datasets) via SHA-256 manifests and publish honest held-out predicted-vs-measured error bars and failure disclosures.
- [x] **TODO V3-093 (Global Uncertainty Quantification & Sobol Variance Sensitivity Engine):** Add Sobol quasi-Monte Carlo, Latin Hypercube, and Polynomial Chaos Expansion (PCE) engines computing first-order and total-effect Sobol indices that attribute predicted build failure directly to specific physical tolerances.
- [x] **TODO V3-094 (Authentic Physics-Driven Multi-Objective Yield & Tolerance-Centering Optimizer):** Replace all synthetic yield surrogates in Co-Inventor with authentic Pareto optimization (Nelder-Mead, SPSA, Bayesian surrogate-assisted search verified by exact physics) over real MNA, EM, STA, thermal, and QEC evaluators.
- [x] **TODO V3-095 (Expanded Machine-Checked Formal Proofs):** Expand the formal proof suite in `formal/` to verify Kirchhoff/charge conservation, sparse LU pivoting invariants, Pantelides structural rank, multi-radix noise-margin bounds, and admission fail-closed safety.
- [x] **TODO V3-096 (End-to-End Real-Scale Reference Invention Regression Gallery):** Ship and continuously test 10+ complete real-scale inventions in CI (switched-mode buck converter PCB, closed-loop MCU motor controller, 16-bit SKY130 ALU, RV32 SoC, 2.4 GHz RF amplifier, coupled transmon QPU + $d=17$ QEC, acausal electro-thermal actuator).

---

## Track 12: High-Scale 3D Viewport, Cluster CLI & Version 1.0 Release Readiness (`apps/electrophysics-3d`, `ep-kernel-cli`)

*(Full math/physics spec: [TRACK_12_VIEWPORT_CLUSTER_V1_AUDIT.md](./v3-specs/TRACK_12_VIEWPORT_CLUSTER_V1_AUDIT.md))*

- [x] **TODO V3-097 (High-Scale 100k+ Polygon 3D/WebGPU Viewport & Live Multiphysics Field Shaders):** Upgrade `apps/electrophysics-3d` with GPU instancing, hierarchical LOD, WebGPU/WebGL2 volumetric EM/thermal/IR-drop/current-density shaders maintaining 60 FPS on large silicon masks and 16-layer PCBs.
- [x] **TODO V3-098 (Headless Cluster Batch Runner, Scriptable Project API & Signoff Dossier Generator):** Expand `ep-kernel-cli` with parallel multi-core sweep execution, deterministic JSON/HTML/Markdown engineering signoff dossiers, and scriptable automation.
- [x] **TODO V3-099 (Interactive Physics-Assumption Transparency Cards & Guided Invention Workflows):** Surface exact governing equations, valid operating envelopes, active calibration tier, and unmodeled-risk warnings inside every studio panel alongside guided "invent -> simulate -> stress -> export" workflows.
- [x] **TODO V3-100 (Sovereign Version 1.0 Release Audit & Cross-Platform Desktop Packaging):** Execute full cross-platform desktop release verification (Windows/Linux/macOS installers, zero-warning clean workspace, 100% differential oracle & public-calibration scorecard pass, explicit Tier 4 physical-build signoff gate).