# Electrophysics Lab (Invention Lab) — Canonical Master Plan

> **Status:** Authoritative forward-looking roadmap (`main` baseline: `672a2ec`, **32 / 32 CI workflows green**).
> **Format:** `Sections -> Tasks -> TODOs` so any contributor can read the exact platform state, claim one open `[ ]` item, verify it against our automated test suites, and continue the work without drift.
> **Legacy Ledgers:** Historical phase records remain preserved in [`ROADMAP.md`](../ROADMAP.md), [`docs/master-plan/00_INDEX.md`](master-plan/00_INDEX.md), and [`docs/V8_INDEPENDENT_EDA_ROADMAP.md`](V8_INDEPENDENT_EDA_ROADMAP.md). Whenever a conflict appears, **this document wins**.

---

## Section 0: Vision, Hardware Lifecycle Scope & Sovereignty Rules

**Goal:** Build a sovereign, flagship, industry-grade 3D hardware invention laboratory grounded in first-principles physics, mathematics, and electronics, where anyone can invent, design, redesign, simulate, stress-test, and calculate real-world build success percentages across the complete hardware lifecycle:

    1. Digital Logic Lab        -> Binary (0/1), Ternary (0/1/2), Quaternary (0/1/2/3), and arbitrary N-radix logic
    2. Silicon & Circuit Lab    -> Transistors, multi-level voltage margins, nonlinear SPICE, custom layouts, DRC/LVS/RCX, GDSII
    3. Chips & Accelerators Lab -> CPUs, GPUs, TPUs/NPUs, SoCs, user-invented ISAs, microcontrollers, ELF/DWARF firmware
    4. Packaging & PCB Lab      -> Chip packaging, multi-layer schematics/PCBs, routing, SI/PI, EMI, 3D electrothermal, Gerber/STEP
    5. Quantum Hardware Lab     -> Qubits/qutrits/qudits, pulse & open-system Lindblad physics, cryogenics, QEC, QPU GDSII

### Non-Negotiable Rules
1. **100% Sovereign Core (Zero External Runtime Dependencies):** Every physics solver, compiler, layout checker, and exporter is built natively in pure Rust (`crates/ep-kernel/`) and compiles identically for native desktop and WebAssembly (`ep_kernel_wasm.wasm`). Independent reference engines are used strictly inside offline CI differential verification tracks — never bundled, required, or relied upon at runtime.
2. **Open Engineering Standards Only (Zero Competition Bleed):** Support open hardware interchange formats (SPICE `.cir`/`.sp`, Verilog-2005 `.v`, GDSII `.gds`, SPEF, standard S-expression PCB/schematic files, Gerber RS-274X, Excellon, STEP, ELF32/DWARF, Intel HEX, OpenQASM/OpenPulse) alongside our native arbitrary-radix logic and custom-architecture representations. Competition-specific formats, submission packagers, and unrelated domains are strictly excluded from the core software.
3. **Deterministic First-Principles Physics:** Core solvers enforce physical laws (KCL/KVL, energy conservation, passivity, CPTP/trace preservation) and fail closed on invalid or non-physical inputs. Black-box approximations never replace deterministic physics solvers.
4. **Physics-Based Real-World Build Success %:** Every design computes a real-world build success percentage directly from physics, mathematics, and component/process tolerances even before physical prototyping, clearly paired with its validation tier (**Model-Predicted** vs. **Hardware-Calibrated**) and an explicit list of unmodeled physical risks.

---

## Section 1: Physics-Based Real-World Build Success % Engine

**Crate surface:** `crates/ep-kernel/ep-core/src/yield_report.rs`, `crates/ep-kernel/ep-circuit/src/monte_carlo.rs`, `crates/ep-kernel/tests/yield_aggregator_oracle.rs`, `crates/ep-kernel/tests/monte_carlo_oracle.rs`

### Task 1.1 — Unified Statistical Yield & Build-Success Engine
- [x] Deterministic Latin-Hypercube / seeded Monte Carlo corner sweeps in `ep-circuit/src/monte_carlo.rs` with native-vs-WASM bit-identical digests (`monte_carlo_oracle.rs`).
- [x] Unified 7-mode failure aggregation without trial double-counting in `ep-core/src/yield_report.rs` (`yield_aggregator_oracle.rs`).
- [x] **TODO 1.1.1:** Expose a unified `PhysicsBuildSuccessReport` across **all 5 labs** (Logic, Silicon, Chips/SoC, PCB, Quantum) returning:
  1. `predicted_build_success_pct` with Wilson 95% confidence interval (`XX.X% +/- Y.Y%`) computed from PVT corners, noise/voltage margin survival, thermal headroom, DRC/LVS/SI-PI rules, and QEC thresholds.
  2. `validation_tier`: `MODEL_PREDICTED_PRE_HARDWARE` vs. `HARDWARE_CALIBRATED` vs. `PHYSICALLY_QUALIFIED`.
  3. `dominant_failure_modes`: ranked breakdown pinpointing which corner, node, trace, hotspot, or qubit limits yield.
  4. `unmodeled_risk_disclosures`: explicit list of physical factors not yet anchored to lab measurements (e.g., wafer defect density, solder-joint variance, stray package parasitics).
- [x] **TODO 1.1.2:** Wire live `PhysicsBuildSuccessReport` into the 3D workbench HUD so every design edit updates the predicted real-world build success % in real time.

**Acceptance:** `cargo test -p ep-core -p ep-circuit -p ep-kernel --test monte_carlo_oracle --test yield_aggregator_oracle --locked`

---

## Section 2: Digital Logic Lab (Binary, Ternary, Quaternary & N-Radix)

**Crate surface:** `crates/ep-kernel/ep-logic/`, `crates/ep-kernel/ep-mixed/`

### Task 2.1 — Multi-Radix Simulation, HDL Synthesis & Formal Equivalence
- [x] 7-state event simulator supporting Binary (`0/1`), Ternary (`0/1/2`), Quaternary (`0/1/2/3`), and custom-radix gates.
- [x] Verilog-2005 RTL synthesis, static timing analysis (STA), VCD export, and ROBDD/ROMDD equivalence checking.
- [x] Mixed-signal RTL + analog transient differential verification (`Track 6G`: 5/5 RTL suites, `< 5 mV` parity, `0.001%` ring-oscillator period).
- [x] **TODO 2.1.1:** Add full 4-level quaternary voltage-margin verification (`0 V / 1.1 V / 2.2 V / 3.3 V`) including eye collapse under capacitive load, supply droop, and clamp corners.
- [x] **TODO 2.1.2:** Add arbitrary N-radix custom gate truth-table synthesizer + automated counterexample finder across exhaustive and boundary input vectors.

**Acceptance:** `cargo test -p ep-logic -p ep-mixed --locked` + `Track 6G` CI green.

---

## Section 3: Transistor, Circuit & Silicon Chip Lab

**Crate surface:** `crates/ep-kernel/ep-circuit/`, `crates/ep-kernel/ep-chip/` (`lvs.rs`, `rcx.rs`, `freeform_layout.rs`), `crates/ep-kernel/ep-thermal/`

### Task 3.1 — Sparse Nonlinear SPICE & Physical Silicon Signoff
- [x] Stage-accurate TR-BDF2 + adaptive LTE stepping + 1000+ node sparse LU solver (`Track 6A`, `Track 10B`).
- [x] Standard-cell and freeform CMOS layout compilation, DRC/LVS/RCX, SPEF parasitic extraction, multi-corner STA, and binary GDSII v6.0 stream export (`Track 6B`, `Track 10C`).
- [x] **TODO 3.1.1:** Add stiff nonlinear switching, inductive flyback, and BJT-MOSFET coupled transient corner stress benchmarks.
- [x] **TODO 3.1.2:** Expand hierarchical multi-bit ALU silicon signoff from 4-bit to full 8-bit/16-bit top-level physical DRC/LVS/PEX and multi-corner STA (`TT/SS/FF`).
- [x] **TODO 3.1.3:** Audit `ep-chip/src/lvs.rs` and `ep-chip/src/rcx.rs` on adversarial layout topologies (floating wells, shorted power rails, multi-layer via stacks, parasitic coupling caps).

**Acceptance:** `cargo test -p ep-circuit -p ep-chip --locked` + `Track 6A`, `Track 6B`, `Track 10B`, `Track 10C` CI green.

---

## Section 4: Processors, AI Accelerators, SoCs & Firmware Lab

**Crate surface:** `crates/ep-kernel/ep-chip/`, `crates/ep-kernel/ep-avr/`

### Task 4.1 — CPUs, Custom ISAs, GPUs, TPUs & Heterogeneous SoCs (Pass L9 Complete)
- [x] **Pass L9 (`8f44568`):** Spec-exact RISC-V RVC detection (`(word & 0b11) != 0b11`), direct `Cpu::from_elf32` with `.bss` `memsz` bounds enforcement, and full 45-instruction RV32IM ELF32 bit-exact differential (`benchmarks/phase8/rv32im-full-isa.S`, `v4 chip CI oracles`).
- [x] INT8/per-axis QDQ systolic TPU verified bit-exact (INT32) and `0.000e+00` relative error (`v4 chip CI oracles`).
- [x] SIMT GPU warp scheduler (bank conflicts, divergence/reconvergence stack), heterogeneous SoC roofline/NoC/DVFS thermal loop, and user-defined custom ISA opcode hooks (`custom_arch.rs`).
- [ ] **TODO 4.1.1:** Expand custom SoC builder to compose heterogeneous tiles (CPU + GPU + NPU/TPU + L1/L2 cache + NoC) with unified area/power/thermal floorplan and Build Success % scoring.
- [ ] **TODO 4.1.2:** Add privilege/interrupt/timer exception testing and multi-peripheral MMIO stress tests to `Rv32ElfDebugger` (`elf_debugger.rs`).

### Task 4.2 — Embedded MCU & Mixed-Signal Firmware Co-Simulation (Pass L10 Next)
- [x] 8 / 8 byte-for-byte AVR microcontroller instruction and peripheral benchmarks (`Track 6D`) + ELF32/DWARF source debugger (`Track 10E`): ALU/CRC8/LPM, GPIO, Timer0/1/2 CTC & PWM, USART0 TX, INT0/INT1/PCINT0/1, SPI, `RETI`/`SREG`, 1 KB EEPROM, Timer1 16-bit `TEMP`.
- [x] **TODO 4.2.1 (Pass L10):** Differential verification of `SAR ADC`, `USART0 RX` + `RXCIE0`, `TWI` NACK/bus-error edge cases, and Watchdog Timer (`WDT`).
- [x] **TODO 4.2.2 (Pass L10):** Closed-loop `ep-avr` PWM -> `ep-mixed` analog RC filter -> `SAR ADC` feedback differential benchmark.

**Acceptance:** `cargo test -p ep-chip -p ep-avr --locked` + `v4 chip CI oracles`, `Track 6D`, `Track 10E` CI green.

---

## Section 5: Chip Packaging, PCBs & Multi-Physics Lab (Pass L11)

**Crate surface:** `crates/ep-kernel/ep-packager/`, `crates/ep-kernel/ep-pcb/`, `crates/ep-kernel/ep-em/`, `crates/ep-kernel/ep-thermal/`

### Task 5.1 — Die Packaging, Multi-Layer PCB EDA & SI/PI/Thermal
- [x] Chip packager (`ep-packager`) with bondwire/bump parasitics, SSO bounce, and sealed evidence.
- [x] 2L/4L PCB schematic ERC, polygon pours, A* autorouter, bidirectional S-expression PCB/schematic round-trip, Gerber/Excellon/BOM/STEP export, and SI/PI verification (`Track 6C`, `Track 10D`).
- [x] Sparse 2D/3D FVM Laplace-Poisson EM (`ep-em`) and Fourier thermal/cryo/electromechanical PDEs (`ep-thermal`) (`Track 10A`, `Track 6E`).
- [x] **TODO 5.1.1 (Pass L11):** Stress-test `ep-em` (`solver_2d`, `solver_3d`, `tline`) and `ep-thermal` (`pde`, `cryo`, `aging`) for boundary-condition stability, mesh/grid convergence invariance, and energy conservation under hostile inputs.
- [x] **TODO 5.1.2 (Pass L11):** Audit `ep-pcb` router, differential-pair length matching, copper-pour island clearance, and STEP 3D collision checks.

**Acceptance:** `cargo test -p ep-packager -p ep-pcb -p ep-em -p ep-thermal --locked` + `Track 6C`, `Track 6E`, `Track 10A`, `Track 10D` CI green.

---

## Section 6: Quantum Computers & QPU Hardware Lab

**Crate surface:** `crates/ep-kernel/ep-quantum/`

### Task 6.1 — Full-Stack QPU Physics, Cryo, QEC & Silicon Layout
- [x] Removed competition-specific code and UI (`672a2ec`) to keep `ep-quantum` strictly focused on industry-grade quantum hardware engineering.
- [x] 3-level DRAG qutrit & 6-level two-transmon CZ open-system Lindblad solvers (Strang splitting), stochastic dispersive I/Q readout, 6 hardware modalities, MPS (up to 500 qubits), OpenQASM/OpenPulse, dilution-fridge cryo heat-load bridge, rotated surface/color/qLDPC DEM QEC, and parametric superconducting QPU GDSII layout (`Track 6F`, `Track 12`).
- [x] **TODO 6.1.1:** Extend multi-level qutrit/qudit gate synthesis and cross-resonance / flux-tunable coupler crosstalk modeling in `ep-quantum` so users can experiment with ternary/quaternary quantum logic alongside binary qubits.
- [x] **TODO 6.1.2:** Connect `ep-quantum` QPU layout parasitics directly to `ep-em` 3D capacitance/resonator extraction and `PhysicsBuildSuccessReport` (reporting predicted logical error rate and cryostat survival %).

**Acceptance:** `cargo test -p ep-quantum --locked` + `Track 6F`, `Track 12` CI green.

---

## Section 7: 3D Invention Workbench & Release Hardening (Pass L12)

**App surface:** `apps/electrophysics-3d/`, `crates/ep-kernel-wasm/`

### Task 7.1 — Interactive 3D Hardware Invention Freedom
- [x] Interactive 3D workbench running live `ep_kernel_wasm.wasm` with automated browser smoke tests (`Browser 3D smoke`, `v4 Rust kernel`, `Windows local quick start`).
- [ ] **TODO 7.1.1 (Freeform Scratchpad Build & Wire):** Enable placing, connecting, editing, and saving arbitrary user-invented components (transistors, binary/ternary/quaternary gates, custom CPU/GPU/TPU blocks, PCB components/traces, and qubits) directly in the 3D scene without being locked to presets.
- [ ] **TODO 7.1.2 (Seamless Multi-Scale Drill-Down):** Link hierarchical zoom transitions (`Full System -> PCB -> Package -> Silicon Die / QPU -> Transistor / Gate`) with preserved netlist connectivity and automatic solver handoff.
- [ ] **TODO 7.1.3 (One-Click Automated Stress-Test & Fault Pinpointing):** Add a single-button PVT + noise + thermal + fault sweep panel that highlights the exact failing wire, transistor, hotspot, or qubit directly in 3D and updates Build Success %.

### Task 7.2 — Native-vs-WASM Parity, Fuzzing & Release Sign-Off (Pass L12)
- [ ] **TODO 7.2.1 (Pass L12):** Automated cross-domain bit-exact determinism suite verifying native desktop vs. `wasm32` (`ep_kernel_wasm.wasm`) across all 5 labs.
- [ ] **TODO 7.2.2 (Pass L12):** Negative-control & fuzzing audit on all untrusted user input parsers (SPICE, Verilog, ELF32, Intel HEX, PCB S-expr, GDSII, OBJ, OpenQASM, JSON live payloads) guaranteeing fail-closed errors and zero panics.

**Acceptance:** `cargo test --workspace --locked`, `cargo clippy --workspace --all-targets -- -D warnings`, `npm test`, `npx tsc --noEmit`, and 32/32 CI workflows green.

---

## Section 8: Built-In Co-Inventor & Automation Interface

**Crate surface:** `crates/ep-kernel/src/topology_coinventor.rs`, `crates/ep-kernel/src/live.rs`

### Task 8.1 — Propose -> Verify -> Score Invention Loop
- [x] Native physics-in-the-loop NSGA-II topology Co-Inventor (`topology_coinventor.rs`) wired to real SPICE MNA and 3D EM solvers.
- [ ] **TODO 8.1.1:** Stabilize a versioned headless CLI / JSON batch runner (`ep-kernel` stdio/file mode) so automated design loops can submit circuit, multi-radix logic, CPU/TPU, PCB, or QPU candidates, run fail-closed physics + `PhysicsBuildSuccessReport`, receive structured counterexamples/failing corners, and iterate cleanly without any external runtime coupling.
- [ ] **TODO 8.1.2:** Export verified Co-Inventor designs directly to standard open fabrication formats (`.v`, `.cir`, `.gds`, `.kicad_pcb`, `.qasm`) with SHA-256 provenance manifests.

**Acceptance:** `cargo test -p ep-kernel --locked` (`topology_coinventor` and `live_contract` suites).

---

## Section 9: Physical Hardware Calibration & Qualification Path

**Doc surface:** `docs/VERIFICATION_STATUS.md`, `benchmarks/evidence/`

### Task 9.1 — Upgrading Designs from `Model-Predicted` to `Hardware-Calibrated`
- [x] Strict provenance gates separating simulation parity from measured physical hardware (`docs/VERIFICATION_STATUS.md`).
- [ ] **TODO 9.1.1 (Minimum-Cost Bench Protocol Generator):** Emit exact bench measurement plans (oscilloscope/logic-analyzer capture vectors, thermal camera points, or foundry shuttle test structures) showing which physical measurements most reduce uncertainty in `PhysicsBuildSuccessReport`.
- [ ] **TODO 9.1.2 (Held-Out Hardware Ingestion):** Support importing SHA-256-sealed physical lab measurements (CSV/oscilloscope/VNA/wafer-lot records) to calibrate device tolerances and upgrade reference designs from `MODEL_PREDICTED_PRE_HARDWARE` to `HARDWARE_CALIBRATED`.

---

## Section 10: Contributor Handoff Protocol

Anyone continuing work on Electrophysics Lab follows this exact 5-step loop:

1. **Check Section 0 Guardrails:** Confirm the change stays inside the 5 hardware labs, adds zero external runtime dependencies, and introduces no competition-specific formats or unverified physics shortcuts.
2. **Claim One Atomic `[ ]` TODO:** Pick one concrete TODO above and trace its crate and test surface.
3. **Verify Locally Before Pushing:**
   - `cargo fmt --all -- --check`
   - `cargo clippy --workspace --all-targets -- -D warnings`
   - `cargo test --workspace --locked`
   - `npm test`
   - `cd apps/electrophysics-3d && npx tsc --noEmit` (when UI is touched)
4. **Confirm All CI Tracks Green:** All 32 GitHub Actions workflows must pass with zero silent skips.
5. **Update This Plan:** Flip the completed `- [ ]` to `- [x]` with its exact commit SHA so the next contributor starts from verified truth.