# Electrophysics Lab — Sovereign V3 Technical & Physics Specifications

This directory holds the canonical mathematical, physical, numerical, and architectural contracts for all **100 atomic TODOs** in [`docs/MASTER_PLAN_V3.md`](../MASTER_PLAN_V3.md).

Every contributor—human or automated—MUST inspect the relevant track spec and target in-repo folders before writing code. No TODO may be checked off in `MASTER_PLAN_V3.md` until every governing equation, hard physical invariant, fail-closed negative control, quantitative acceptance oracle, and arbitrary-input UI/CLI/IPC contract listed here is satisfied and green in CI.

## Mandatory 7-Part Contract Per TODO

1. **In-Repo Target Folders & Files** — exact crates/modules to upgrade in place (no duplicate parallel engines).
2. **Governing Math & Physics** — exact PDEs, ODEs, Hamiltonians, conservation laws, and constitutive models.
3. **Major & Minor Numerical Details** — discretization, limiting, conditioning, unit conventions, boundary conditions, and edge cases.
4. **Hard Physical Invariants** — machine-checked conservation, passivity, causality, positivity, and dimensional laws.
5. **Fail-Closed Negative Controls** — exact refusal conditions for singular, unphysical, out-of-envelope, or malformed inputs.
6. **Quantitative Acceptance Oracles** — analytic solutions, convergence orders, tolerance thresholds, and scale targets.
7. **Arbitrary-Input UI / CLI / IPC Wiring** — mandatory user-authored input path (preset-only stubs are forbidden).

## Sovereign Identity & Naming Rule

All modules, docs, and protocols use 100% first-party Electrophysics Lab terminology and neutral international open standards (IEEE, IEC, ISO, SPICE netlist syntax, Verilog-A, IEEE 1364/1800, GDSII v6.0, LEF/DEF, Liberty `.lib`, IEEE 1481 SPEF, SDC, SDF, Gerber RS-274X/X2, Excellon, IPC-2581, STEP AP214/AP242, Touchstone `.sNp`, IBIS, ELF/DWARF, RISC-V ISA, Wishbone/AXI4, VCD, SMT-LIB2, BTOR2, OpenQASM 2/3, OpenPulse, `.dem`, FMI 2.0/3.0, SCPI, HDF5, SKY130A, GF180MCU, ASAP7). Third-party software brand names are forbidden in committed specs and code.

## Track Specification Index

| Track | Spec Document | TODO Range | Wave |
|---|---|---|---|
| Track 0 | [`TRACK_00_ARCHITECTURE_IPC.md`](./TRACK_00_ARCHITECTURE_IPC.md) | `V3-001` – `V3-006` | Wave 1 |
| Track 1 | [`TRACK_01_FREEFORM_UX_MULTISCALE.md`](./TRACK_01_FREEFORM_UX_MULTISCALE.md) | `V3-007` – `V3-014` | Wave 1 |
| Track 2 | [`TRACK_02_VERILOGA_COMPACT_SPICE_TCAD.md`](./TRACK_02_VERILOGA_COMPACT_SPICE_TCAD.md) | `V3-015` – `V3-024` | Wave 2 |
| Track 3 | [`TRACK_03_FULLWAVE_EM_THERMAL_CRYO.md`](./TRACK_03_FULLWAVE_EM_THERMAL_CRYO.md) | `V3-025` – `V3-032` | Wave 3 |
| Track 4 | [`TRACK_04_HDL_SYNTHESIS_STA_FORMAL.md`](./TRACK_04_HDL_SYNTHESIS_STA_FORMAL.md) | `V3-033` – `V3-040` | Wave 2 |
| Track 5 | [`TRACK_05_SILICON_PNR_SIGNOFF_PDK.md`](./TRACK_05_SILICON_PNR_SIGNOFF_PDK.md) | `V3-041` – `V3-049` | Wave 2 |
| Track 6 | [`TRACK_06_SOC_COMPUTE_VERIFICATION.md`](./TRACK_06_SOC_COMPUTE_VERIFICATION.md) | `V3-050` – `V3-057` | Wave 3 |
| Track 7 | [`TRACK_07_PCB_SIPI_PACKAGE_MIXED.md`](./TRACK_07_PCB_SIPI_PACKAGE_MIXED.md) | `V3-058` – `V3-065` | Wave 2 |
| Track 8 | [`TRACK_08_QUANTUM_HARDWARE_DYNAMICS.md`](./TRACK_08_QUANTUM_HARDWARE_DYNAMICS.md) | `V3-066` – `V3-074` | Wave 3 |
| Track 9 | [`TRACK_09_QUANTUM_COMPILER_QEC_FT.md`](./TRACK_09_QUANTUM_COMPILER_QEC_FT.md) | `V3-075` – `V3-083` | Wave 3 |
| Track 10 | [`TRACK_10_ACAUSAL_DAE_FMI_FLOWS.md`](./TRACK_10_ACAUSAL_DAE_FMI_FLOWS.md) | `V3-084` – `V3-089` | Wave 4 |
| Track 11 | [`TRACK_11_CALIBRATION_UQ_OPTIMIZATION.md`](./TRACK_11_CALIBRATION_UQ_OPTIMIZATION.md) | `V3-090` – `V3-096` | Wave 4 |
| Track 12 | [`TRACK_12_VIEWPORT_CLUSTER_V1_AUDIT.md`](./TRACK_12_VIEWPORT_CLUSTER_V1_AUDIT.md) | `V3-097` – `V3-100` | Wave 4 |