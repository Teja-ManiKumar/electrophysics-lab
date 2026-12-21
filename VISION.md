# Electrophysics Lab - Ultimate Goal & Technical Vision

## Ultimate Goal

Build a **complete, self-contained, physically honest open-source engineering laboratory** in pure Rust (native desktop + WebAssembly) where anyone can design, simulate, debug, and export real hardware across the entire vertical computing stack—from semiconductor transistors and silicon layouts to 4-layer PCBs, embedded microcontrollers, electro-thermal mechanics, and cryogenic quantum processors—**with zero proprietary EDA lock-in and zero unverified physical claims**.

---

## Core Architectural Pillars

1. **Zero Vendor Lock-In (`ep-kernel` Pure Rust + WASM):**
   Every core solver and manufacturing exporter—nonlinear SPICE MNA, sequential logic & STA, SKY130 silicon DRC/LVS/RCX/GDSII, 4-layer PCB routing/DRC/SI-PI/Gerber/Excellon, ATmega328P MCU execution, 2D/3D thermal PDEs, dilution cryostat quench modeling, symplectic electromechanics, and quantum Lindblad/MPS/QEC—runs deterministically offline with native and browser parity.

2. **Open Fabrication & Interchange Standards:**
   Designs created inside Electrophysics Lab speak open industry formats: **SPICE (`.cir`), Verilog-2005 (`.v`), GDSII v6.0 (`.gds`), KiCad 8 (`.kicad_pcb`), Gerber RS-274X, Excellon Drill, Intel HEX (`.hex`), and OpenQASM / OpenPulse**.

3. **Four-Tier Fail-Closed Verification Ladder:**
   - **Tier 1 - Native & WASM Kernel Parity:** Workspace `cargo test`, `clippy -D warnings`, and zero-skip WASM/React workbench checks across Ubuntu and Windows.
   - **Tier 2 - Live External-Tool Differential Oracles (Track 6A-6G):** Automated CI verification against independent external industry engines (`ngspice`, KLayout `0.30.14`, OpenSTA `2.0.17`, KiCad `8.0.9`, `avr-gcc` + `libsimavr`, NumPy/SciPy, and Icarus Verilog) with SHA-256 sealing and mandatory fail-closed negative controls.
   - **Tier 3 - Statistical PDK & Multi-Domain Yield (Frontiers 1-2):** Source-authenticated process+mismatch models, Monte Carlo yield with Wilson 95% confidence bounds, and top-level physical ALU DRC/LVS/PEX signoff.
   - **Tier 4 - Physical Hardware Qualification (`#74`, `#89`):** Real laboratory measurements, calibrated instruments (FPGA, SCPI/oscilloscope, sigrok, wafer-lot/thermal holdout datasets), original provenance, and independent human review before any claim of `PHYSICALLY_QUALIFIED`.

4. **Scientific Honesty by Construction:**
   Software parity against external simulators never masquerades as physical bench validation. Unqualified models remain explicitly labeled until calibrated against held-out physical measurements.

---

## Living Trackers

- **Canonical Master Plan (Sections -> Tasks -> TODOs — Single Source of Truth):** [`docs/MASTER_PLAN.md`](docs/MASTER_PLAN.md)

- **Master 96-Phase & v8.0 EDA Roadmap:** [`ROADMAP.md`](ROADMAP.md)
- **v8.0 Independent EDA Checklist (Complete):** [`docs/V8_INDEPENDENT_EDA_ROADMAP.md`](docs/V8_INDEPENDENT_EDA_ROADMAP.md)
- **Track 6 Live External-Tool Oracles (6A-6G Complete — 7/7 Green):** [`docs/TRACK6_EXTERNAL_ORACLE_ROADMAP.md`](docs/TRACK6_EXTERNAL_ORACLE_ROADMAP.md)
- **Track 7 Lean 4 Machine-Checked Formal Proofs (25/25 Theorems Green):** [`formal/lean/README.md`](formal/lean/README.md)
- **Track 8 Audit P0/P1 Hardening (Waves 1-3 Complete - 6/6 Closed):** [`ROADMAP.md`](ROADMAP.md)
- **Track 9 Unrestricted Invention Platform (Waves 4-9 & Challenges 1-16 Complete - 6/6 Closed):** [`ROADMAP.md`](ROADMAP.md)
- **Physical Qualification & Verification Status (`#74`, `#89` Open):** [`docs/VERIFICATION_STATUS.md`](docs/VERIFICATION_STATUS.md)