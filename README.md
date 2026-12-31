# Electrophysics Lab

An open-source, deterministic Rust + WebAssembly + 3D workbench for simulating hardware across four connected abstraction layers:

1. **Digital Logic (`ep-logic`)** - Binary, ternary, quaternary (Q4), and custom-radix 7-state event simulation, Verilog-2005 RTL synthesis, static timing analysis (STA), VCD export, and ROBDD/ROMDD equivalence checking.
2. **Silicon Chips & SoC (`ep-chip`, `ep-circuit`, `ep-thermal`, `ep-packager`)** - SKY130A / GF180 PDK corner MNA, DRC/LVS/RCX, binary GDSII v6.0 stream export, multi-corner STA, RV32IM / SIMT GPU / systolic TPU execution with ELF/DWARF debugging, coupled 2D/3D thermal PDEs, and Latin-Hypercube Monte Carlo yield analysis.
3. **PCBs & Embedded Boards (`ep-pcb`, `ep-em`, `ep-avr`, `ep-mixed`)** - 2D schematic capture with ERC, 2L/4L PCB routing, bidirectional KiCad 7/8 `.kicad_pcb` and `.kicad_sch` round-trip, STEP 3D, Gerber/Excellon/BOM export, 2D/3D Laplace-Poisson EM extraction, S-parameters/PDN analysis, SPICE (`OP`/`DC`/`AC`/`TRAN`/`NOISE`/`FFT`), and cycle-accurate ATmega328P / Arduino C co-simulation.
4. **Quantum Systems & QPU Hardware (`ep-quantum`)** - 3-level DRAG and 6-level two-transmon CZ open-system Lindblad solvers (Strang splitting), stochastic dispersive I/Q readout demodulation, 6 hardware modality models, multi-round DEM QEC (surface, color, qLDPC), magic-state cultivation + cryostat heat-load bridging, and parametric superconducting QPU GDSII layout.

Every solver compiles to both **native Rust** (Tauri v2 desktop) and **WebAssembly** (`ep_kernel_wasm.wasm`) from a single codebase with zero external runtime dependencies.

---

## Master Plan & Technical Vision

- **Canonical Engineering Roadmap (Sections -> Tasks -> TODOs):** [`docs/MASTER_PLAN.md`](docs/MASTER_PLAN.md)
- **Active Industry-Depth & Freeform Roadmap (v3):** [`docs/MASTER_PLAN_V3.md`](docs/MASTER_PLAN_V3.md) (supersedes completed [`docs/MASTER_PLAN_V2.md`](docs/MASTER_PLAN_V2.md))
- **Ultimate Technical Vision:** [`VISION.md`](VISION.md)
- **Modular Crate Architecture:** [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md)

---

## Quick Start

### Prerequisites
- Rust (stable, with `wasm32-unknown-unknown` target for browser builds)
- Node.js 20+

### Run Tests & Launch Locally

```bash
# 1. Run the Rust workspace test suite
cargo test --workspace --locked

# 2. Run the Node.js & WASM integration suite
npm test

# 3. Build the WASM kernel and start the interactive 3D web workbench
cd apps/electrophysics-3d
npm ci
npm run build:wasm
npm run dev
```

For Windows desktop builds (`.exe`, `.msi`, NSIS via Tauri v2), see [docs/planning/DESKTOP_BUILD.md](docs/planning/DESKTOP_BUILD.md).

---

## Modular Crate Workspace

Each physics and EDA engine lives in its own Rust crate under `crates/ep-kernel/` and can be used independently without pulling in the UI or unrelated domains. See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the dependency graph and standalone usage examples.

| Layer | Crates | Highlights |
| --- | --- | --- |
| **Core** | `ep-core` | SI units, SHA-256-verified constants (`data/reference-library/`), admission bounds |
| **Logic** | `ep-logic` | 7-state multi-radix simulator, Verilog-2005 synthesis, STA, VCD, ROBDD |
| **Chips & SoC** | `ep-chip`, `ep-circuit`, `ep-thermal`, `ep-packager` | Sparse/nonlinear SPICE MNA, SKY130A GDSII/DRC/LVS/RCX, RV32IM/GPU/TPU, ELF/DWARF, Fourier thermal PDE |
| **PCBs & Board Lab** | `ep-pcb`, `ep-em`, `ep-avr`, `ep-mixed` | KiCad 7/8 S-expr, Gerber/Excellon/STEP, 2D/3D EM solver, SI/PI, ATmega328P + Arduino C co-sim |
| **Quantum** | `ep-quantum` | 3-level DRAG, 6-level CZ, I/Q readout, DEM QEC, cryostat bridge, parametric QPU GDSII |
| **Dispatch & UI** | `ep-kernel`, `ep-kernel-wasm`, `apps/electrophysics-3d` | Unified JSON/binary live protocol shared identically by native Tauri IPC and browser WASM |

---

## Verification & Honest Scope Limits

- **Master Plan V3 Complete (100/100 Computational TODOs):** Full-stack engineering solvers across all 13 tracks (`docs/v3-specs/`), 10 real-scale reference inventions (`benchmarks/v3_gallery/MANIFEST.json`), headless multi-core cluster CLI + SHA-256-sealed signoff dossiers (`ep-kernel-cli --gallery-dossiers` / `--verify-dossier`), 100k+ instanced 3D viewport shaders, and 6-lab live physics-assumption transparency cards. See [docs/VERIFICATION_STATUS.md](docs/VERIFICATION_STATUS.md) and [docs/TUTORIALS_INVENT_TO_EXPORT.md](docs/TUTORIALS_INVENT_TO_EXPORT.md).
- **Differential Oracles & Formal Proofs (CI):** Core solvers are cross-checked in GitHub Actions against neutral open-source differential oracles and **49 machine-checked Lean 4 theorems** (`0 sorry`, `0` custom axioms) in [`formal/lean/README.md`](formal/lean/README.md), plus public calibration benchmarks in [`benchmarks/calibration/MANIFEST.json`](benchmarks/calibration/MANIFEST.json).
- **Tier 4 Physical-Build Honesty Gate (`UNQUALIFIED_NO_GO`):** Version 1.0 delivers maximum computational fidelity and SHA-256-sealed public benchmark scorecards, while strictly gating unmeasured physical fabrication signoff across explicit epistemic tiers: `MODEL_PREDICTED_PRE_HARDWARE` -> `HARDWARE_CALIBRATED` -> `PHYSICALLY_QUALIFIED`. Unmeasured user designs always remain `MODEL_PREDICTED_PRE_HARDWARE`, and physical fabrication signoff remains **`UNQUALIFIED_NO_GO`** until independent held-out laboratory measurements are ingested.
- **Standalone Benchmarks & External Files:** While core kernels pass differential checks on representative circuits and layouts, this project is not a drop-in replacement for decades-old industrial suites on arbitrary production designs. External bug reports and real-world test files (`.sp`, `.v`, `.gds`, `.eppcb`, `.elf`, `.qasm`) are welcome - see [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[MIT](LICENSE)