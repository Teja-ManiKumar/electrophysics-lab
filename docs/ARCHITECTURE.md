# Architecture

Electrophysics Lab is structured as a modular Rust Cargo workspace with a thin TypeScript/React/Three.js frontend. Every solver crate is pure Rust (`#![forbid(unsafe_code)]` in core kernels) and compiles identically to native x86_64/ARM64 and `wasm32-unknown-unknown`.

## Hardware Stack & Crate Boundaries

```text
apps/electrophysics-3d  (React + Three.js + Tauri v2 shell)
          |
          v  ep-kernel/live/1 (identical JSON & binary EPWF protocol)
   +------+------------------------+
   |  Tauri native IPC (desktop)   |  ep-kernel-wasm (browser)
   +--------------+----------------+
                  v
              ep-kernel  (stateless live dispatcher + admission control)
                  |
    +-------------+-------------+--------------------+
    v             v             v                    v
  Logic       Chips & SoC    PCBs & Board Lab     Quantum
 --------    -------------  ------------------   --------------
 ep-logic    ep-chip        ep-pcb               ep-quantum
             ep-circuit     ep-em                ep-kickmix
             ep-thermal     ep-avr
             ep-packager    ep-mixed
                  |
                  v
               ep-core  (SI units, SHA-256 reference library, budgets)
```

## Using Individual Crates Standalone

Because solvers are split into separate workspace crates, you can depend on a single domain directly without compiling the UI or unrelated simulators:

- **`ep-kickmix`** - Standalone fault-tolerant quantum circuit IR, 64-lane bit-sliced simulator, Fiat-Shamir + Clopper-Pearson verifier, Gidney arithmetic, SelectSwap QROAM, pure-Rust `.npz`/`.zip`/`.kmx`/`.kmb` codecs, and Benchmark I-III compilers. Depends only on `serde`, `serde_json`, and `sha2`.
- **`ep-em`** - Standalone 2D/3D sparse Laplace-Poisson finite-volume solver for microstrip RLGC/S-parameters and planar transmon Maxwell capacitance matrices.
- **`ep-circuit`** - Pure-Rust sparse MNA solver (`OP`, `DC`, `AC`, `TRAN` TR-BDF2, `.NOISE`, `.FOUR`, `.STEP`, `.SUBCKT`).
- **`ep-quantum`** - Open-system Lindblad/Strang solvers (3-level DRAG, 6-level CZ), stochastic dispersive I/Q readout, MPS, Pauli-frame and DEM QEC, and cryostat heat-load estimation.

Run unit tests for any single crate without building the rest of the workspace:

```bash
cargo test -p ep-kickmix
cargo test -p ep-quantum
cargo test -p ep-em
cargo test -p ep-circuit
cargo test -p ep-pcb
```

## Provenance & Fail-Closed Design

1. **Deterministic Replay:** Stochastic solvers (Monte Carlo yield, DEM QEC, I/Q readout, Fiat-Shamir verification) use explicit seeded PRNGs so native Rust and WASM runs produce bit-identical results.
2. **Fail-Closed Admission:** Invalid geometry, non-finite parameters, missing grounds, uncleaned ancillas, or noise levels above QEC threshold return explicit refusal reasons rather than clamped or fabricated numbers.
3. **Reference Data Integrity:** Physical constants and device parameters in `data/reference-library/` and `data/cad-specs/` are verified against SHA-256 manifests at load time.

## Historical Archive

Earlier research-phase design logs and legacy experiments are preserved in Git history under tag `archive/v11-full-research`.