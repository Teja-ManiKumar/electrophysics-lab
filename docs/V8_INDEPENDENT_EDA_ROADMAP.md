# Electrophysics Lab v8.0 — Self-Contained Independent EDA Roadmap

**Core Principle:** Zero third-party vendor lock-in. Every physics solver, logic simulator, silicon exporter, PCB generator, and microcontroller toolchain lives natively inside our pure-Rust `ep-kernel` (compiled for desktop & WASM). We speak **open manufacturing and interchange standards** (SPICE, Verilog, GDSII, Gerber RS-274X, Excellon, Intel HEX) so anything invented offline in Electrophysics Lab can be verified and physically fabricated without depending on external proprietary EDA suites.

---

## Execution Order & Live Status

| Phase | Domain | Target Crates / Modules | Status |
| :--- | :--- | :--- | :--- |
| **Phase 1** | Core Fundamentals, Analog Semiconductors & Native SPICE I/O | `ep-circuit`, `pbrTextures.ts`, `world.ts` | **Complete** |
| **Phase 2** | Sequential Logic, Timing Analysis & Native Verilog RTL Engine | `ep-logic`, `LogicStudio` | **Complete** |
| **Phase 3** | Silicon Devices, Parasitics, LVS & Native GDSII Writer | `ep-chip`, `ep-circuit`, `Bay2Foundry` | **Complete** |
| **Phase 4** | Native Multi-Layer PCB Layout, DRC & Gerber/Excellon/BOM Generator | `ep-pcb`, `BayBoard` | **Complete** |
| **Phase 5** | Full AVR8 Instruction Set, Expanded Built-In C Compiler & Active Parts | `ep-avr`, `BoardStudio` | **Complete** |
| **Phase 6** | Quantum Pulse Calibration, Noise Models & Multi-Physics Signoff | `ep-quantum`, `ep-mech`, `ep-mixed` | **Complete** |

---

## Phase Breakdown & Exit Criteria

### Phase 1 — Core Fundamentals & Self-Contained Analog Core
- [x] Fix mirrored procedural FR-4 `bCB` texture artifact (`pbrTextures.ts`)
- [x] Clear stale `[BOARD]` live footer telemetry when switching workspaces (`world.ts`)
- [x] Add pure-Rust Shockley Diode (`IS`, `N`, `RS`, `BV`/`IBV` Zener breakdown) with $C^1$ exponential limiting (`ep-circuit/src/devices.rs`)
- [x] Add pure-Rust Ebers-Moll NPN/PNP BJT (`IS`, `BF`, `BR`, `VAF`) with exact KCL conservation (`ep-circuit/src/devices.rs`)
- [x] Add pure-Rust VCVS / Rail-Clamped Op-Amp primitive (`ep-circuit/src/devices.rs`)
- [x] Add zero-dependency SPICE `.cir` parser & exporter (`ep-circuit/src/spice_io.rs`)
- [x] Verify KCL residuals, diode/Zener regulation, BJT amplifier biasing, op-amp closed-loop gain, and SPICE round-trip parity in `cargo test`

### Phase 2 — Logic & Custom ICs (`ep-logic`)
- [x] Sequential elements: D/JK/T flip-flops, registers, counters, finite state machines (FSMs)
- [x] Clocked event-driven simulation with gate propagation delays, STA ($f_{\max}$/slack) & dynamic setup/hold violation checks
- [x] Native pure-Rust synthesizable **Verilog RTL** exporter (binary + encoded multi-radix blocks)
- [x] Waveform inspection directly in the docked Logic Analyzer

### Phase 3 — Chips & Silicon (`ep-chip` + `ep-circuit`)
- [x] Continuous multi-region MOSFET physics & SKY130A parasitic RC extraction (`rcx.rs`) on standard cells
- [x] Native Layout-vs-Schematic (**LVS**) netlist isomorphism check (`lvs.rs`)
- [x] Native pure-Rust **GDSII v6.0** binary stream writer & round-trip parser (`gdsii.rs`) for custom cells and hierarchical `SREF` macros
- [x] One-click `.spice` + `.gds` SHA-256 fabrication bundle export from Silicon CAD (`BundleExporter.tsx` + `siliconTapeout.mjs`)

### Phase 4 — PCB & Hardware (`ep-pcb` + Board Lab)
- [x] Real parametric component footprints (THT & SMD) with multi-layer trace routing & vias
- [x] Copper pour ground/power planes + full clearance, width, and IPC-2152 thermal DRC
- [x] Native pure-Rust **Gerber RS-274X** (copper, mask, silkscreen, outline), **Excellon Drill**, and **BOM CSV** generator

### Phase 5 — Arduino & Embedded Systems (`ep-avr` + Board Lab)
- [x] Complete ATmega328P opcode, Timer0/1/2 PWM, external/timer interrupts, ADC, I2C, SPI, and UART peripheral accuracy
- [x] Expanded built-in C subset compiler (arrays, loops, functions, ISR hooks, pin/peripheral helpers)
- [x] Active electronics catalog in 3D Board Lab: diodes, Zeners, NPN/PNP BJTs, op-amps, 555 timers, shift registers, regulators, and displays

### Phase 6 — Quantum, Electromechanics & Remaining Domains
- [x] Lindblad / Kraus decoherence calibration and OpenPulse schedule export
- [x] Coupled electro-thermal-mechanical transient co-simulation across all workspaces