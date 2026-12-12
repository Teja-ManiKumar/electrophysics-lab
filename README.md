# Electrophysics Lab - v11.0.0 Standalone Desktop & Web EDA Workbench

**Simulation Evidence != Physical Validation.** Electrophysics Lab is a standalone 3D computing, electronics, silicon, SoC, embedded board, and quantum simulation workbench powered by a unified Rust/WASM kernel (`ep-kernel`) with **zero external runtime dependencies** (Law 8). Every numerical claim carries explicit model provenance, SHA-256 vault integrity, and fail-closed physical honesty boundaries (`Level-1 INSUFFICIENT_MODEL_DATA` / `Level-2 UNQUALIFIED_NO_GO` until independently measured hardware evidence is supplied).

[Master Plan Index](docs/master-plan/00_INDEX.md) · [57/57 Acceptance Ledger](docs/master-plan/05_ACCEPTANCE_LEDGER.md) · [Desktop Build Guide](docs/planning/DESKTOP_BUILD.md) · [Reference Library (9/9 SHA-256)](data/reference-library/) · [96-Phase Roadmap](ROADMAP.md) · [Verification Status](docs/VERIFICATION_STATUS.md) · [Actions](https://github.com/Teja-ManiKumar/electrophysics-lab/actions)

> **Ultimate Goal & Technical Vision:** Build a complete, zero-vendor-lock-in pure-Rust physics and full-stack hardware lab (analog, silicon GDSII, 4-layer PCB, MCU/SoC, thermal/cryo/mech, quantum) audited fail-closed against live external EDA tools and bounded by honest physical qualification gates. Read [VISION.md](VISION.md).

## Track 6 Live External-Tool Differential Oracles (6A-6G Complete — 7/7 Green)
Every major `ep-kernel` hardware domain is now audited fail-closed in GitHub Actions against live external industry tools (98/98 main-branch workflows green):
- **Track 6A (`ep-circuit`):** Live `ngspice` nonlinear DC sweep and TR-BDF2 transient parity (`f768ba0`).
- **Track 6B / 6B-Ext (`ep-chip`):** Live **KLayout `0.30.14`** DRC + `LayoutToNetlist` MOS3 LVS and **OpenSTA `2.0.17`** 3-corner (FF/TT/SS) combinational & sequential Setup/Hold STA (`9a8ad3d`, `dd61435`).
- **Track 6C (`ep-pcb`):** Live **KiCad `8.0.9`** (`kicad-cli` DRC + 12-Gerber/Excellon export) and independent **NumPy `1.26.4`** RF/S-parameter/PDN/JLCPCB-ZIP differential verification (`d0ca6e1`, `244c152`).
- **Track 6D (`ep-avr`):** Live **`avr-gcc 7.3.0`** + **`libsimavr 1.6`** differential execution of compiled ATmega328P C firmwares with 0-cycle parity on ALU/CRC-8 and Timer0 Fast PWM/ISR plus USART0 TX parity (`565b42f`).
- **Track 6E (`ep-thermal` + `ep-mech`):** Live **SciPy `1.11.4`** (`splu`/`expm_multiply`/`solve_ivp(Radau)`) + **NumPy `1.26.4`** parity on 2D thermal PDEs (`2.10e-12 K`), dilution cryostat quench/BCS collapse (`2.75e-07 K`), and symplectic DC motor/locked-rotor transients (`dE/E=5.85e-14`, `3d417aa`).
- **Track 6F (`ep-quantum`):** Live **SciPy `1.11.4`** + **NumPy `1.26.4`** parity on 4-qubit SWAP-routed MPS (`1-F=6.66e-16`), 2-qubit Lindblad `expm` superoperator (`TrErr=1.00e-13`), OpenQASM 2.0, GF(2) Clifford/QEC, and 60 dB cryo/Purcell physics (`5f7920a`).
- **Track 6G (`ep-logic` + `ep-mixed`):** Live **Icarus Verilog `12.0`** (`iverilog`/`vvp`) 3-way RTL/gate parity (full adder, 3-bit counter, Q4 counter/inverter) + **`ngspice-42`** mixed-signal parity (`0.287 mV` RC bridge, `0.038%` ring oscillator, `0.000 mA` bus contention SOA, `fb13b07`).

## Track 7 Lean 4 Formal Verification (`formal/lean/` — 25/25 Theorems Verified)

Every push to `main` compiles and axiom-audits 25 zero-`Mathlib`, zero-`sorry` machine-checked theorems on **Lean `4.14.0`** (`.github/workflows/track7-lean4-formal-proofs.yml`, `6b2746c`, run `48960004997`):
- **`EpFormal.Admission` (5 theorems):** Exact interactive (`1..6`) and offline 512 MB dense-arena (`1..11`, refusing all `n >= 12`) qubit boundaries, plus fail-closed MNA/thermal/Monte Carlo gates.
- **`EpFormal.CliffordSymplectic` (10 theorems, zero axioms):** `H`/`S`/`CNOT`/`CZ` involutions, `CZ = H_t · CNOT · H_t`, `CZ` symmetry, and GF(2) symplectic inner-product invariance.
- **`EpFormal.QecRepetition` (5 theorems):** Distance-3 syndrome = majority, exhaustive weight-1 correction (weight `>= 2` failure), and distance-5 weight-2 correction (weight `>= 3` failure).
- **`EpFormal.SymplecticEnergy` (2 theorems):** Universal discrete implicit-midpoint brushed DC motor energy conservation for all step sizes `dt`, plus locked-rotor RL conservation.
- **`EpFormal.OpcodeDisjoint` (3 theorems):** All 44 ATmega328P instruction patterns canonical and pairwise disjoint across all 65,536 `BitVec 16` words.

See [`docs/TRACK6_EXTERNAL_ORACLE_ROADMAP.md`](docs/TRACK6_EXTERNAL_ORACLE_ROADMAP.md) for the full ledger, verification metrics, and open checklists.
## v11.0.0 Release Highlights (Tracks 1-5C + Reproducible Windows Desktop Release)

All `v8.0`, `v9.0`, and `v10.0` independent EDA tracks are merged on `main` with strict TypeScript (`tsc --noEmit`), Rust 1.100 Clippy (`-D warnings`), and 1,356 Node.js verification tests green:

| Track / Subsystem | v11.0.0 Capabilities | Kernel & Verification Surface |
| --- | --- | --- |
| **Track 1 - SPICE Signoff & Analog Lab** | Pure-Rust `.SUBCKT` expansion, nonlinear `.TRAN` rectifier/transient time-domain oscilloscope plotter (`tStop`/`dt`), DC sweep, and DC-linearized AC Bode analysis (Zener, 2N2222 BJT, LM358 Op-Amp, RC/RLC) | `ep-circuit`, `SpiceAnalogPanel.tsx`, `tests/v10-t1-*.test.mjs` |
| **Track 2 - Verilog-2005 RTL Synthesis** | Synthesizable Verilog-2005 parser & gate/DFF elaborator, interactive RTL editor with 4 templates, static timing analysis (STA), setup/hold verification, and VCD waveform export | `ep-logic`, `LogicHdlTimingPanel.tsx`, `tests/v10-t2-*.test.mjs` |
| **Track 3 - 2D Schematic Capture, ERC & KiCad Round-Trip** | Freeform drag-and-wire 2D schematic canvas with orthogonal Manhattan routing, live WASM Electrical Rules Check (`schematicErc`), 2L/4L PCB CAD with 45-degree routing, JLCPCB `.zip` export, and bidirectional KiCad 7/8 `.kicad_pcb` S-expression export/import | `ep-pcb`, `SchematicCapturePanel.tsx`, `PcbEditorPanel.tsx`, `tests/v10-t3-*.test.mjs` |
| **Arduino IDE & Silicon Tape-Out (`v9.0`)** | Persistent ATmega328P AVR session with Arduino C compiler, Serial Monitor/Plotter, SSD1306 I2C OLED, 20-pin GPIO/6-PWM/74HC595, plus SKY130A GDSII v6.0 binary stream, DRC, LVS, and RCX signoff | `ep-avr`, `ep-chip`, `BoardStudio.tsx`, `SiliconTapeoutPanel.tsx` |

## v5.0.0 Baseline Highlights (57/57 Work Packages VERIFIED)

All **57 master-plan work packages across Phases 01–10** are `VERIFIED` on `main` (see [05_ACCEPTANCE_LEDGER.md](docs/master-plan/05_ACCEPTANCE_LEDGER.md)):

| Workspace / Subsystem | v5.0.0 Standalone Capabilities | Physical Honesty Boundary |
| --- | --- | --- |
| **Quantum Lab** | OpenQASM 2/3, DRAG pulse & Lindblad dynamics (<=6q dense), RV32IM hybrid mid-circuit feedback, 500-qubit Pauli-frame rotated surface QEC, offline MPS (`ep-quantum`) | `SIMULATED_PHYSICS_MODEL` — no live QPU certification |
| **Silicon CAD** | Multi-corner BSIM/Shichman-Hodges MNA (`TT`/`SS`/`FF`, -40..125 °C), passive tolerances, 1.95 V SKY130 core SOA guard, coupled 2D/3D thermal & forensics (`ep-circuit`, `ep-thermal`) | Level-1 `INSUFFICIENT_MODEL_DATA`; Level-2 `UNQUALIFIED_NO_GO` |
| **Logic & Custom ICs** | Binary, Balanced/Unbalanced Ternary, Q4, and custom-radix event simulation, hierarchical 3D IC packager with SHA-256 seals, multi-radix ALU composer (`ep-logic`) | Software characterization only; not foundry signoff |
| **SoC Architect** | Live RV32IM CPU + SIMT GPU + Systolic INT8/Q4 TPU + NoC packet routing + DVFS thermal loop + AI Co-Inventor deterministic optimizer (`ep-chip`, `ep-kernel`) | Conditional architectural model; not fabricated silicon |
| **Board Lab (Phase 10)** | Linked 3D breadboard, 2D schematic, and 3D PCB views; standalone RV32IM MCU peripheral bus (GPIO, 12-bit ADC, PWM, Timer, 1-Wire, I2C, SPI, UART); **38-module** SHA-256-sealed sensor/actuator catalog; end-to-end `Sensor -> MCU -> Logic -> Output` automation | Datasheet-anchored transfer functions; mains/over-voltage warnings fail closed |
| **Build-Success % Engine (Phase 09)** | 1,000+ trial parallel Latin-Hypercube Monte Carlo engine, 7-domain failure aggregator, Wilson 95% CI, 3D failure highlighter, SHA-256 sealed yield bundles | `CONDITIONAL_SIMULATED_YIELD` (`UNKNOWN` if any part is uncalibrated); never physical yield |
| **Track 4A: Mixed-Signal Co-Sim** | ATmega328P Timer0 PWM / custom Intel HEX & Verilog-2005 RTL outputs coupled directly into `ep-mixed` + `ep-circuit` RC/RL loads with live oscilloscope & thermal rise overlay (`R_theta`/`C_thermal`) | `ep-kernel` (`mixedSignalCosim`) + `BoardStudio` Co-Sim tab + zero-skip WASM suite |
| **Track 4B: SKY130A Multi-Cell GDSII** | Pitch-matched hierarchical standard cells (`sky130_and2`, `sky130_or2`, `sky130_inv3_chain`) with full DRC/LVS/RCX/GDSII round-trip signoff, interactive mask layer toggles (FEOL/BEOL), nm cursor & DRC polygon overlays | `ep-chip` (`layout`/`lvs`/`rcx`/`gdsii`) + `SiliconTapeoutPanel` + zero-skip WASM suite |
| **Track 5A: Industrial SPICE Analysis** | Adjoint `.NOISE` spectral density & integrated SNR, `.FOUR`/FFT harmonic THD, `.PARAM`/`.STEP` parametric sweeps & `.MEAS` signoff metrics | `ep-circuit` (`spice_analysis`) + `ep-kernel` + zero-skip WASM suite |
| **Track 5B: RTL-to-GDSII Silicon Compiler** | End-to-end Verilog-2005 synthesis to pitch-matched SKY130A `sky130_fd_sc_hd` row placement, 2-layer Manhattan routing, DRC/LVS/RCX/GDSII round-trip & FF/TT/SS post-route multi-corner STA | `ep-kernel` (`rtl_to_gds`) + `ep-logic` + `ep-chip` + `SiliconTapeoutPanel` |
| **Track 5C: Closed-Loop PCB SI/PI & Fab Signoff** | Coupled microstrip diff-pair `Z_diff`/skew, complex ABCD frequency-swept S-parameters (`S11`/`S21`) & TDR, multi-branch PDN `|Z_pdn(f)|` with MLCC ESR/ESL & fail-closed Gerber/Excellon gate | `ep-pcb` (`sipi`) + `PcbEditorPanel` + zero-skip WASM suite |
| **Desktop & Web Shell** | Tauri v2 Windows desktop app (`v11.0.0`, native `ep-kernel` IPC; `embedBootstrapper` WebView2) + WebAssembly browser workbench + 4-tier Graphics Quality Presets (`Ultra` -> `Low`) + 11 Guided Academy missions | Verified offline via Phase 39 source ZIP & double-build receipt (`ace54b8b...`) |

### Quick Start

```bash
# 1. Run the full Node.js verification suite (1,300+ tests)
npm test

# 2. Run the native Rust kernel workspace suite
cargo test --workspace --locked

# 3. Build WASM kernel & launch the interactive 3D workbench (Vite)
cd apps/electrophysics-3d
npm ci
npx tsc --noEmit
npm run build:wasm
npm run dev

# 4. Run Playwright E2E gates (all 6 workspaces)
npx playwright test e2e/wp104-v5-release.spec.ts
```

For reproducible Windows `v11.0.0` desktop installers (`electrophysics-lab.exe`, NSIS, MSI, WebView2 smoke, and SHA-256 receipt), see [docs/planning/DESKTOP_BUILD.md](docs/planning/DESKTOP_BUILD.md). Note: installers use Tauri `embedBootstrapper` (offline on Windows 10/11 systems with WebView2 preinstalled; requires internet only if WebView2 Runtime is absent).

---

## Phase 0 merged-stage ledger (software only)

All **96 research-software phase source trees (Stages A–Q)** are integrated on `main`. This is a source/software milestone, **not** complete physical validation, a production authorization or proof that every aspirational feature is implemented.

| Stage | Phases | Merged PR | Exact merge commit on `main` |
| --- | --- | --- | --- |
| M | 73–77 | [#94](https://github.com/Teja-ManiKumar/electrophysics-lab/pull/94) | [`5c7215b2372b5647f094f9e822dcf5409b091411`](https://github.com/Teja-ManiKumar/electrophysics-lab/commit/5c7215b2372b5647f094f9e822dcf5409b091411) |
| N | 78–83 | [#90](https://github.com/Teja-ManiKumar/electrophysics-lab/pull/90) | [`e5d258318063e14e0995c93451dfaaa93fbf45b5`](https://github.com/Teja-ManiKumar/electrophysics-lab/commit/e5d258318063e14e0995c93451dfaaa93fbf45b5) |
| O | 84–88 | [#91](https://github.com/Teja-ManiKumar/electrophysics-lab/pull/91) | [`6cf6167d6c5be86e96dfd97f77921cf8243558b9`](https://github.com/Teja-ManiKumar/electrophysics-lab/commit/6cf6167d6c5be86e96dfd97f77921cf8243558b9) |
| P | 89–92 | [#92](https://github.com/Teja-ManiKumar/electrophysics-lab/pull/92) | [`1979781e29073a6e6c6c762e859eede03db56fe5`](https://github.com/Teja-ManiKumar/electrophysics-lab/commit/1979781e29073a6e6c6c762e859eede03db56fe5) |
| Q | 93–96 | [#93](https://github.com/Teja-ManiKumar/electrophysics-lab/pull/93) | [`adcb4299eeb184940b286dadb1b3bc351e82b092`](https://github.com/Teja-ManiKumar/electrophysics-lab/commit/adcb4299eeb184940b286dadb1b3bc351e82b092) |

| Verified in scoped research software / authentic primitive-cell flow | Still open or explicitly NO-GO |
| --- | --- |
| Stage M's four Q4 primitive cells have native Magic **DRC=0**, unique root-level Netgen terminal LVS with exact pins and RC PEX evidence. | **0/6 complete physical ALUs** independently pass top-level DRC/LVS/PEX; a passed primitive is not a passed ALU. |
| Source-pinned SKY130/open_pdks provenance and SHA-256 auditing; strict **1.95 V** SKY130 core four-terminal SOA guard. | No active authenticated process/mismatch statistical expressions in the audited model; the genuine **4,000 primitive + 2,400 ALU** trial campaign has **not** been performed. Level-1 `INSUFFICIENT_MODEL_DATA`, yield `UNKNOWN`. |
| Stages N–Q provide bounded 3D, AI Co-Inventor, invented ISA/TPU/QPU references, and optional FPGA/instrument/GDS intake, with fail-closed software tests. | Stage O yield is **synthetic**, not silicon yield. No independently calibrated physical holdout, authenticated full ALU silicon, trusted reviewer authorization, or fabrication signoff. Level-2 `UNQUALIFIED_NO_GO`. |

Review exact-commit [GitHub Actions](https://github.com/Teja-ManiKumar/electrophysics-lab/actions), [verification](https://github.com/Teja-ManiKumar/electrophysics-lab/blob/main/docs/VERIFICATION_STATUS.md) and [roadmap](https://github.com/Teja-ManiKumar/electrophysics-lab/blob/main/ROADMAP.md) before drawing any conclusion from a green software check.


**Simulation Evidence != Physical Validation.** This project helps design, simulate, inspect and test computing inventions without fabricating evidence or promising silicon performance.

[96-phase roadmap](ROADMAP.md) · [Electrophysics Lab v2 master plan](docs/planning/MASTER_PLAN.md) · [Reference library](data/reference-library/) · [Verification status](docs/VERIFICATION_STATUS.md) · [Continuation guide](docs/CONTINUATION_GUIDE.md) · [Actions](https://github.com/Teja-ManiKumar/electrophysics-lab/actions)

```bash
npm test                 # Node software suite
npm start                # localhost:8080
```

| Domain | Verified research software | Still open |
| --- | --- | --- |
| 3D Workbench | Canonical scene wiring, source-level tests and staged interaction tools | No guaranteed GPU performance or fabrication-complete scene |
| AI Co-Inventor | Human-approved edits, bounded topology search, synthetic seeded optimization | No calibrated transistor yield or autonomous signoff |
| Custom ISA, TPU and quantum | Bounded interpreters, ONNX comparisons and idealized quantum references | No full RISC-V Linux boot, physical TPU, or live QPU certification |
| Hardware Bridge | Candidate FPGA/GDSII interfaces, SCPI and trace ingestion | No authorized fabrication or independent physical calibration |
| Four SKY130 Q4 primitive cells | **4/4 authentic Magic DRC 0, Netgen unique LVS and PEX** | Six physical ALUs are **not yet verified** |
| Model provenance | 783 SHA-inventoried files; 150 selected includes, 0 active statistical expressions | Level-1 **INSUFFICIENT_MODEL_DATA**; Level-2 **UNQUALIFIED_NO_GO** |

**Phase 0 is the software integration milestone, not universal physical qualification.** The original detailed README follows; its limitations and source records are retained.

---

# ⚗ Invention Lab

An interactive computing invention laboratory: design, assemble, simulate, experiment with,
and evaluate **electronics, binary/ternary/multivalued logic, analog and digital chips,
CPUs, GPUs/TPUs and other computing architectures, and quantum circuits**.



## The mission

Simulation outcomes must **predict real hardware behavior within stated tolerances** — and the
platform never claims more than it can prove:

- Every component carries **model provenance** (what model is used, what it ignores).
- Every physical parameter carries a **tolerance** (e.g. resistors ±5%).
- Every design run produces a **validation report**: checks with pass/warn/fail/unknown verdicts,
  statistical confidence, and an explicit list of *assumptions & unknowns*.
- **Verdict discipline (post-audit):** the requested analysis must actually execute (a failed or
  unsupported run can never contribute to a PASS); an electrically incomplete design (undriven
  inputs, bus contention) can never PASS; **any uncalibrated assumption caps the verdict at WARN**
  ("mathematically correct, physically unverified"); and reports separate four evidence stages —
  **execution**, **mathematical correctness**, **cross-solver agreement**, and **independent
  physical validation**, the last of which is always `none` until real measurements are supplied.
- Monte Carlo support: sample parameters within their tolerances and observe output spread.
- Nothing is ever marked "safe to build" without documented evidence. If a component has no
  validated model, the report says **unknown** — it does not quietly pass.

This follows George Box's maxim: *"all models are wrong; the practical question is how wrong do
they have to be to not be useful."*

## Quick start

```bash
npm start          # zero dependencies — starts http://127.0.0.1:8080
npm test           # complete versioned test suite (node --test)
```

Open [http://127.0.0.1:8080](http://127.0.0.1:8080), pick a lab, load an example from the menu,
press **▶ Run**. Every design gets a verdict badge (✔ PASS / ⚠ WARN / ✘ FAIL / ? UNKNOWN) and a
full report in the **Report** tab. Press **?** for the beginner tutorial.


## 3D computing playground foundation (new)

The Logic, Chip and Quantum labs now include a **3D View** toggle that renders the
**same design and connections** in a dependency-free WebGL workspace. Orbit, zoom,
select, add components, Shift-drag to move, and click 3D output/input sockets to
connect existing typed ports. Toggle **2D Wiring** to use the precise diagram editor.
Existing simulation solvers, project files and scientific validation remain shared.

The **Build Evidence** tab does not fabricate a physical build-success percentage.
It reports current design checks, states when real-world probability is **not
estimated**, and offers a separately labelled educational resistor-divider
Monte Carlo experiment. The latter calculates a *conditional model-only*
scenario pass percentage under explicit Gaussian and independence assumptions,
not physical manufacturing yield.

See [docs/3D-PLAYGROUND-FOUNDATION.md](docs/3D-PLAYGROUND-FOUNDATION.md)
for implemented capabilities, limitations, and the roadmap to multi-scale
semiconductor / processor / quantum invention workflows.

Our long-term goal is that simulation evidence becomes sufficiently validated
to support **the same specific engineering decisions** as physical evidence
inside demonstrated operating envelopes, with traceable uncertainty and
justified probabilities. Physics and mathematics make modeling possible, but
unmeasured model discrepancy and fabrication variation prevent universal
simulation-to-physical equivalence claims.

## Hierarchical computing assemblies (Phase 5 foundation)

In the Logic, Chip and Quantum labs, use **Assemblies** to capture a set of
components as a reusable module, place independent copies, and explore one
subsystem in the 3D view. The template stores its registered parts, parameters,
internal wires, and exposed input/output sockets. Placed copies expand into
**real flat-netlist components and typed wires** so existing simulators keep
their authority. The design's group metadata round-trips with project JSON;
the browser module library can be imported/exported separately.

This is one-level modular design and 3D visual drill-in, **not** yet a
transistor-accurate multi-level CAD/fabrication system. Copying a working logic
or chip module never implies a real-world physical validation PASS or a
manufacturing success percentage.

See [docs/ASSEMBLIES.md](docs/ASSEMBLIES.md) for interface contracts, the
module-library format, risks, tests and roadmap.

## Parametric Nested Computing Modules (Phase 6)

The reusable module shelf can now **compose modules inside other modules**.
Choose two or more existing assembly groups, capture their actual typed
cross-connections, expose numeric parameters, and place a nested copy with
edited component values. Hierarchies are compiled into the **same real
blocks and wires** used by the Logic, Chip and Quantum solvers; 3D child
drill-in is an inspection view, not a substitute simulation.

Import/export uses versioned module-library JSON and remains compatible with
Phase 5's original one-level module library files. Cycles, incompatible
interfaces, duplicate connections, invalid numeric values and invalid child
references are rejected before altering the project.

[Phase 6 implementation and limitations](docs/NESTED-MODULES.md)

## RISC-V architecture lab and independent numerical references (Phase 7)

A new **RISC-V RV32I** lab accepts bounded, real 32-bit machine-code words.
It models a single unprivileged RV32I 2.1 integer hart with registers,
byte-addressed memory, branch/jump execution and explicit traps. An example
computes x3 = 12 and stops at EBREAK. It remains separate from the original
IL-8 pipeline CPU Lab and does **not** claim cycle-accurate processor timing
or real silicon behavior.

The separate [Phase 7 independent architecture references](.github/workflows/phase7-oracles.yml)
CI workflow uses **GNU RISC-V binutils and QEMU user-mode** to execute a
real RV32I program independently, then compares its output with the
JavaScript interpreter. It also cross-checks two fixed arithmetic workloads
in the AI accelerator model against **real NumPy 2.4.6**. The
[Phase 7 acceptance manifest](benchmarks/phase7/acceptance.json) fails on
missing/duplicate/nonpassing reference evidence. All reports retain
source/fixture fingerprints and a clearly absent physical-validation stage.

The research findings and their limits are summarized in
[Phase 7 Data and Validation](docs/PHASE7-DATA-AND-VALIDATION.md).
A public PDK link does **not** prove our circuit passed actual DRC/LVS, and
numerical agreement does **not** establish a physically validated build
probability.

## RV32M processor extension and independent architectural evidence (Phase 8)

The **RISC-V RV32I / RV32IM** lab now offers an explicit opt-in RV32IM
profile. It implements all eight ratified RISC-V M-extension multiply,
divide and remainder operations, including signed/unsigned high-half
multiplication, divisor-zero behavior and overflow edge cases. Plain
RV32I still rejects M instructions.

A separate [Phase 8 QEMU differential workflow](.github/workflows/phase8-rv32m.yml)
assembles the [fixed RV32M program](benchmarks/phase8/rv32m-operations.S)
with GNU tools, executes the actual binary in QEMU and compares **all 48
output bytes / 12 frozen reference words** against Invention Lab's
functional emulator. Strict source, commit, case-count and tool-provenance
gates reject missing or fabricated evidence. Earlier Phase 7 QEMU/NumPy
and all Ngspice/Qiskit benchmarks continue independently.

This establishes scoped *software execution agreement*, **not** ISA
certification, cycle-accurate chip timing, physically validated silicon
or a manufacturing-success probability. See
[Phase 8 validation and data dependencies](docs/PHASE8-RV32M-VALIDATION.md).

## ONNX functional inference and independent CPU oracle (Phase 9)

The **AI Accelerator Lab** now includes five interactive, bounded
**ONNX opset-13 float32 inference graph examples**. They cover MatMul,
Gemm, Add, ReLU, Sigmoid and Softmax as 2D fixed-shape tensors,
including two-layer dense-network inference. Unknown ops, unsupported
shapes, unexpected data types and invalid graph references are rejected.

The separate [Phase 9 ONNX Runtime CPU workflow](.github/workflows/phase9-onnx.yml)
creates actual ONNX protobuf graphs and uses a pinned
**ONNX Runtime CPUExecutionProvider** to independently compute all five
outputs. Invention Lab's existing accelerator kernels are then
compared with the real ONNX outputs under a fixed numerical error
budget. [The frozen graph suite](benchmarks/phase9/graphs.json) and
[the acceptance manifest](benchmarks/phase9/acceptance.json) prevent
silently skipping or renaming cases; source/tool versions, file
fingerprints and output checksums are recorded as CI artifacts.

This subset is **not a general ONNX parser or runtime**. It does not
implement full MLPerf, ONNX model zoo, transformer inference, GPU/TPU
microarchitecture, real hardware timing, fabrication verification or
a measured manufacturing-success probability. See
[Phase 9 data, limitations and evidence policy](docs/PHASE9-ONNX-INFERENCE.md).

## Quantized ONNX int8 / uint8 execution with independent references (Phase 10)

In the **AI Accelerator Lab**, a new quantized-ONNX example selector
offers six small 2D **opset-13** examples using `QLinearMatMul`,
`QuantizeLinear` and `DequantizeLinear`. The numerical model
explicitly handles signed/unsigned 8-bit storage, zero-point offsets,
rounding-to-nearest-even, per-tensor float32 scale and output saturation.
It is opt-in and does not replace or loosen the earlier float32 ONNX
inference and 24-case scientific benchmarks.

The independent [Phase 10 ONNX Runtime CPU workflow](.github/workflows/phase10-quantized.yml)
builds and archives **six real ONNX protobuf models**, executes them using
the pinned ONNX Runtime CPU provider, and checks the exact integer
intermediates and final numerical outputs against committed
[inputs](benchmarks/phase10/quantized-cases.json) and
[separate frozen expected values](benchmarks/phase10/acceptance.json).
The acceptance gate rejects missing, duplicate, stale, reordered or
spoofed results and verifies all reference model and output checksums.

This small slice **does not implement the complete ONNX standard,
mixed-precision GPU/TPU hardware, real model accuracy, or a measured
manufacturing-success probability**. See the
[Phase 10 scope and evidence policy](docs/PHASE10-QUANTIZED-ONNX.md).

## Per-axis ONNX and quantized convolution (Phase 11)

The **AI Accelerator Lab** now runs six new examples for **2D
per-axis QuantizeLinear/DequantizeLinear** and **4D NCHW QLinearConv**
with int8/uint8 inputs, per-output-channel weight scales and offsets,
padding, strides and integer bias. Users can inspect quantized
intermediates and convolution output feature maps. The browser uses
a **MODEL-ONLY** arithmetic interpreter.

The independent [Phase 11 ONNX CPU reference workflow](.github/workflows/phase11-onnx-conv.yml)
constructs and executes six actual ONNX opset-13 models in
**ONNX Runtime CPUExecutionProvider**, compares every output against
separate [frozen expectations](benchmarks/phase11/acceptance.json),
verifies source/commit/output hashes and archives the six real model
binaries. All earlier physical honesty checks and scientific CI suites
remain mandatory. Read the
[Phase 11 validation and data limits](docs/PHASE11-CONV-AND-PER-AXIS.md).

Successful external software comparison does **not** imply complete
ONNX compatibility, calibrated GPU/TPU timing or a physically
validated chip manufacturing-success probability.

## Real UCI Iris model-level inference accuracy (Phase 12)

The **AI Accelerator Lab** can now run a small six-hidden-unit neural
network on **30 unseen labeled Iris observations** from a real
[UCI CC BY 4.0](https://archive.ics.uci.edu/dataset/53/iris)
dataset (DOI: `10.24432/C56C76`). The 150 original rows are included
with attribution, and a frozen stratified 120-training/30-holdout
split prevents accidental label/data leakage. Browser output gives the
observed **29/30 holdout accuracy**, actual class confusion and every
sample's predicted class, rather than a simulated device-performance
percentage.

The separate [Phase 12 independent CI workflow](.github/workflows/phase12-iris.yml)
runs a real train-only **scikit-learn MLP** and **actual ONNX Runtime CPU**
model using the same frozen parameters and compares **every three-class
probability vector** with the existing JS accelerator engine. Missing
or altered test rows, source/license attribution, wrong predictions,
stale source hashes, mismatched ONNX binary and fabricated physical
claims fail closed. See [Phase 12 data and validation](docs/PHASE12-IRIS-MODEL-VALIDATION.md).

This is a very small educational model-level correctness benchmark,
**not MLPerf, real GPU/TPU speed/energy, a qualified chip process, or
a measured real-world build-success probability**.

## Real hardware technology-mapping evidence and physical-validation ladder (Phase 13)

**Primary project goal: evidence credible enough to make engineering build/no-build
decisions.** Invention Lab is a computing-hardware and digital-twin
invention platform spanning logic, circuits, novel architectures,
CPU/RTL, GPU/TPU, semiconductor design and quantum systems. The
earlier independent Ngspice/Qiskit/NumPy, RISC-V and ONNX tests are
valuable *software-scope checks*; they do not equal physical-silicon
validation.

A new [real SKY130 mapping workflow](.github/workflows/phase13-sky130.yml)
now tests an actual synthesizable **8-bit ALU** against an independently
formulated reference using **all 262,144 input vectors**, requires real
**Yosys RTL equivalence** and proves that a deliberately incorrect XOR
implementation **fails**. It downloads a pinned **Apache-2.0 SKY130HD
standard-cell Liberty file** (Git blob and fixed original size checked)
and runs genuine **Yosys ABC technology mapping** to produce a
standard-cell gate-level Verilog netlist. Full logs, tool versions,
actual cell counts, exact source/netlist hashes and an evidence artifact
are required; no missing part is treated as PASS.

The [physical-validation readiness ladder](docs/PHASE13-PHYSICAL-VALIDATION-LADDER.md)
separates proven **functional HDL and standard-cell mapping** from
the still **UNKNOWN** engineering stages: real constrained STA, PVT,
place/route/parasitics, DRC, LVS, actual silicon measurements and
calibration on independent physical evidence.

**No physical chip build-success percentage is estimated**, and
technology mapping alone is never called successful fabrication.
Phase 3's measurement/calibration PR remains separately unmerged.

## Independent benchmarking (Phase 2)

Invention Lab's numbers are validated against **real external solvers** — not against its own
tests. `npm run bench` executes 24 cross-solver benchmarks:

- **Ngspice 47** (independent circuit solver, separate process, batch mode): ten circuit
  benchmarks — divider, current-source polarity, RC transient, RC AC sweep, AC phase, RL,
  diode operating points, NMOS and PMOS transfer curves (documented Level-1 parameter
  mapping), and a combined nonlinear transient. All agree within documented tolerances
  (≤ 5e-4 A / 0.005 V / 0.05 dB as appropriate — every tolerance is justified in the case
  definition, never a global magic percentage).
- **Qiskit 2.6.2** (independent quantum reference): eleven qubit state-vector benchmarks
  (gates, Bell, GHZ, Deutsch-Jozsa, QFT, seeded sampling within 4 sigma) — all agree after
  index-convention mapping and global-phase normalization.
- **Independent NumPy qudit reference**: qutrit/ququart gate sequences, labelled honestly as
  "independent mathematical reference agreement" (Qiskit itself was not executed for qudits).

The benchmarks have already paid for themselves: their first run exposed and pinned down
**five real defects** the original test suite missed (inductor-transient NaN, a non-unitary T
gate, a Qiskit index-mapping error, a `runAC` single-point NaN, and invalid SPICE inline
comments). See [docs/BENCHMARKING.md](docs/BENCHMARKING.md) for the full protocol, evidence
taxonomy, tolerance rationale, and the explicit boundary: **cross-solver agreement is not
physical validation** — the reports keep those stages separate.

## The labs

| Lab | Engine | Highlights |
|---|---|---|
| **Logic** | discrete-event digital simulator | arbitrary radix (binary/ternary/quaternary), min/max/mod algebra, clocks, D flip-flops, full adders, waveform scope, honest `'Z'` propagation, oscillation detection |
| **Chip** | SPICE-style MNA (DC / transient / AC) | R, C, L, diode (Shockley), NMOS/PMOS (square-law + CLM), op-amp with rails, Newton with source-stepping homotopy, power/thermal/Johnson-noise estimates, SPICE deck export |
| **CPU** | IL-8 8-bit RISC, cycle-level 5-stage pipeline | full assembler, forwarding, load-use stalls, branch flushes, I/O ports; **differential validation**: pipeline result must equal an unpipelined architectural reference |
| **AI** | tensor kernels + analytical accelerator model | f64/f32/int8 precision modes with documented error bounds, conv2d, systolic-array cycles/utilization/energy, trainable XOR MLP (deterministic seed) |
| **Quantum** | pure state-vector qudit simulator | qubits, qutrits, ququarts; H/X/Y/Z/S/T/rotations/CNOT/CZ/SWAP + qudit SHIFT/FOURIER/PHASE/SUM; Bell, GHZ, Deutsch-Jozsa, QFT; exact probabilities + sampled counts with binomial standard errors |
| **Optics** *(plugin)* | paraxial thin-lens ray trace | demonstrates the third-party plugin API end-to-end |
| **Cross-Lab** | pipeline orchestration | CPU → AI accelerator and Quantum RNG → CPU demos with data-consistency verification |

## Design principles

1. **Honesty over flattery.** Unconnected inputs read `'Z'`; AC analysis *refuses* nonlinear
   devices rather than silently linearizing; non-convergent Newton iterations raise an error
   instead of returning a wrong number; the AI performance model calls itself analytical (±30%).
2. **Determinism.** Seeded RNGs everywhere (Monte Carlo, quantum sampling, MLP init) — the same
   design always produces the same result, so validation claims are reproducible.
3. **Differential testing.** The CPU pipeline is checked against a reference interpreter; matrix
   kernels against f64; the RC filter against 1/(2πRC); QFT against the direct DFT.
4. **Everything is a plugin.** Labs, components, examples register into one registry; the UI
   discovers them automatically. See [docs/PLUGIN_API.md](docs/PLUGIN_API.md).

## Project layout

```
index.html            app shell
serve.mjs             zero-dependency static server
js/core/              universal data model (Block, Port, Diagram, units, events, validation, pipeline)
js/labs/logic/        Logic Lab: components.js, engine.js, lab.js
js/labs/chip/         Chip Lab: MNA engine (mna.js, engine.js), SPICE export
js/labs/cpu/          IL-8: isa.js, assembler.js, cpu.js (pipeline + reference)
js/labs/ai/           tensor.js, systolic.js, mlp.js
js/labs/quantum/      qudit.js (state vector), gates.js, algorithms.js
js/plugins/           third-party labs (optics demo) — one import line registers a lab
js/examples/          16 built-in examples + 2 cross-lab pipelines
js/ui/                canvas editor, palette, inspector, scopes, app shell
tests/                Node regression and evidence-integrity suites
docs/                 PLUGIN_API.md, TUTORIALS.md
```

## Data format

Projects are JSON documents (`"format": "invention-lab/1"`) holding blocks, wires and per-lab
metadata. Save/Load round-trips exactly; autosave goes to localStorage. Chip Lab designs export
SPICE decks; reports export as standalone HTML.

## Testing

`npm test` runs the full suite in Node (no browser required):

- core: units, event queue, diagram serialization, Monte Carlo, adapters
- logic: exhaustive truth tables for every gate at radix 2/3/4, quaternary ripple adder,
  `'Z'` propagation, contention warnings, oscillation abort, DFF edge behavior
- chip: divider exactness, RC τ within 1%, −3 dB cutoff within 2%, NMOS Id-Vg vs square law,
  CMOS inverter transfer curve, diode vs bisection reference, op-amp gain, power balance
- cpu: assembler encodings, Fibonacci/XOR-swap programs, forwarding (0 stalls), load-use
  (exactly 1 stall), branch flush accounting, flags, differential pipeline-vs-reference fuzz
- ai: f64 vs naive reference, f32/int8 error bounds, conv2d identities, systolic
  self-consistency, deterministic XOR training
- quantum: Bell/GHZ outcomes within 4σ, Deutsch-Jozsa verdicts, QFT vs direct DFT at 1e-9,
  qutrit SUM/SHIFT/FOURIER, unitarity refusal, state-size guard
- plugin: optics registration + thin-lens physics

## Known limitations (stated, not hidden)

- Analog: level-1 MOSFET (no subthreshold/body/capacitances), ideal op-amp (no GBW/slew),
  no temperature-dependent device models, AC analysis is linear-only.
- Quantum: pure states only — no density matrices, no decoherence channels.
- CPU: multi-byte fetch modeled as one IF cycle; no caches/interrupts.
- AI performance model is analytical (±30% vs typical silicon).
- The platform does not integrate external engines (Ngspice/Verilator/Qiskit) yet — the
  adapter points are the lab `run()` interface and the SPICE/QASM-style exporters.

## License

MIT. Physics constants from NIST/CODATA (2019 SI).


## Phase 30 — research software integration and release limits

The current 30-phase computing research programme includes a reproducible
[Phase 30 full-stack release audit](docs/PHASE30-RESEARCH-SOFTWARE-RELEASE.md)
and source-scoped 2D/3D Evidence Atlas. The release workflow independently
replays the original reference datasets, multi-domain tests, full WebGL
browser smoke, live unmerged PR dependency stack, and SHA256 for **every
original Git-tracked source**. A deterministic complete-source ZIP is
built and verified twice.

**Status must be read accurately:** the software milestone is a RESEARCH
CANDIDATE only after CI passes; it is *not* a foundry-qualified chip, a
universal digital twin, a physical flight simulator or a manufacturing
release. Authentic physical ALU observations = 0, real-world build success
= not estimable. Hardware physical qualification, reliability tests,
independent foundry signoff and final human PR merging remain unresolved.
AeroForge is not in this repository or this release.


## Phase 31 — First principles and conditional physical-model percentages

The **Chip Lab → Build Evidence** panel includes a new interactive battery,
two wires and DC fan example that solves motor/fan torque balance, separates
model-only success percentages from observed hardware success, and allows a
hypothetical speed-model discrepancy range. This generic probability engine
supports controlled model-uncertainty experiments without claiming physical
or manufacturing validation. See [Phase 31](docs/PHASE31-FIRST-PRINCIPLES-DECISIONS.md).


## Phase 32 — researched public physical data and missing-parameter audit

The [public physical-data research and validation report](docs/PHASE32-RESEARCH-PHYSICAL-DATA.md)
and [23-field source-requirements inventory](benchmarks/phase32/public-source-catalog.json)
cover actual physical sources needed to make the conditional battery–two-wire–
motor–fan simulations decision-grade: battery SOC/impedance and aging,
wire/contact/thermal variation, motor control and torque constants,
actual fan pressure/flow, correlated manufacturing populations, source
authenticity, uncertainty and independent holdouts.

Twelve exact research-source URLs include original public motor data
repositories, NASA battery evidence, original manufacturer 3 V motor
ratings and ASME/NASA/NIST validation methods. A different motor's
manufacturer figures may inform a bounded hypothesis, but they **do
not** validate the current fan design. The Chip Lab evidence panel
shows this distinction explicitly, including **0/23 physically
validated target-system requirements**. Original public raw motor
files have not been ingested; a CSV shape check alone is not proof
of source identity or physical model accuracy.


## Phase 33 — real original published BLDC measurements, including sensor failure

The [Phase33 data provenance and measured-source audit](docs/PHASE33-ORIGINAL-BLDC-RAW-ANALYSIS.md)
downloads and pins an **original 421,672-byte, 5,073-row 2026 real
BLDC motor test-bench recording** (Robertas Ūselis, CC BY 4.0), verifies
its original Git object ID and measures bus voltage/current and acquisition
timing. Crucially, the publisher marks the sensor as failed and the
tachometer PG signal is stuck HIGH throughout the file, so **the
500 RPM setpoint is not an observed RPM**. The software reports
speed unknown rather than guessing. This is another 24 V motor, **not**
the current hypothetical 3 V fan or any physically measured ALU.


## Phase 35 — independent physical motor-unit holdout, same operating point

[Phase35 original healthy BLDC dataset cross-device holdout](docs/PHASE35-HEALTHY-BLDC-DEVICES.md)
builds **on top of the completed Phase34 healthy speed validation**.
Three source-locked original healthy 24 V BLDC recordings are checked:
training specimens from motor unit 2 (2,000 and 2,500 RPM settings)
and a **physically separate motor unit 3** held out at the same
2,500 RPM setting. This yields actual measured-tach cross-motor
difference, **not** a calibrated real-world success rate for the
unmeasured 3 V brushed battery–wires–fan invention.

## Phase 36 — Two-regime independently held-out BLDC motor model

[Phase36 original-source independent-device evaluation](docs/PHASE36-BLDC-TWO-REGIME-MODEL.md)
trains a **two-point descriptive** speed and upstream-current model on
motor unit 2's original 2,000/2,500 RPM recordings and evaluates it on
motor unit 3's separately recorded matching operating regimes. The new
2,000 RPM held-out motor3 publisher file is Git-blob-pinned to the
original 23,964,792-byte source. Original PG tachometer data are analyzed
instead of assuming controller speed setpoints equal measured speeds.
Strict replay and adverse-provenance tests preserve independent test-unit
separation and record both empirical model error and the naive setpoint
baseline. This is **not** a physical qualification or success-rate
measurement for the unrelated 3 V brushed motor and fan.

## Phase 37 — Independent original physical-source replay and frozen model audit

[Phase37 independent Python physical-source audit](docs/PHASE37-INDEPENDENT-PHYSICAL-AUDIT.md)
recomputes Phase36's original **425,925 real source sensor readings** entirely
outside the JavaScript analyzer. It checks all four original publisher Git blob
SHA1s and original byte lengths, shaft tach pulse timing, raw upstream current,
two-point **motor2-only training**, **motor3-only holdout** at two matched
controller settings, model prediction errors and uncalibrated setpoint baseline.
A frozen Phase36 source head prevents changing previous implementation under
the guise of revalidation. GitHub CI runs adversarial Python tests, the full
original-source replay, Node regressions and browser/WebGL smoke.

Even an independently reproduced source-device error remains an empirical
check of another manufacturer's **24 V BLDC test bench**, not a calibrated
physical prediction interval, defect probability or real 3 V battery/fan
success percentage. No matched target fan observations exist.

## Phase 38 — live dependency-stack integration preflight (NO merges)

[Phase38 non-destructive merge-readiness report](docs/PHASE38-INTEGRATION-PREFLIGHT.md)
audits the *live* unmerged Phase3–37 GitHub PR dependency graph and attempts
all 35 corresponding merges sequentially into a temporary local worktree
based on main. It records the first actual conflict and its exact filenames,
or runs the Node regression suite on the fully integrated temporary worktree
if the entire graph merges cleanly. This workflow does **not** merge any
GitHub PR or alter main; those actions still require explicit conflict
reconciliation and reviewed integration.

## Phase 39 — reproducible, independently Git-object-verified source research baseline

[Phase39 complete-source research packaging and scientific scope](docs/PHASE39-REPRODUCIBLE-SOURCE-BASELINE.md)
builds an exact deterministic ZIP of every tracked file and records the
current commit, Git tree, original Git blob identity and SHA256 per source file.
An independent verifier opens the ZIP and reconstructs source bytes directly
from original Git object data, refusing missing, changed or invented files.
GitHub CI repeats the archive build and verifies full Node and browser tests.
The baseline is **research software only**, not a fabricated silicon release,
not a physical success probability for an unmeasured motor/fan assembly, and
**not merged to main**. The historical Phase30 PR status policy must be safely
migrated before integration of original open development PRs.

## Phase 40 — Unified scientific evidence and model applicability passports

[Phase40 scientific model passports](docs/PHASE40-EVIDENCE-PASSPORTS.md) define unit-aware source scope, exact motor/device identity, original publisher provenance and physical inference limits. Requests for a 3 V brushed fan are explicitly incompatible with the measured 24 V BLDC brake-bench model. Missing parameters, out-of-range settings and false claims of independent laboratory certification cannot become physical validation; all unmatched physical success estimates remain UNKNOWN.

## Phase 41 — Source-matched hardware candidate and blocking safety gates

[Research hardware candidate and physical-readiness audit](docs/PHASE41-REFERENCE-HARDWARE-READINESS.md) identifies published **Energizer E91 AA alkaline x2** and **Pololu #1592 brushed DC 3 V motor** ratings, including the manufacturer's discontinuation notice and a potential stall-versus-battery voltage-sag incompatibility. Fan/impeller safety rating, exact wire/connector parts, purchased device specimens and original laboratory measurements **do not exist** in this candidate. It is explicitly NOT a frozen, assembled or physically qualified design; no unverified high-speed impeller experiment is authorized.

## Phase 42 — Traceable physical capture planning without invented measurements

[Phase42 original instrument data capture and strict source/approval gate](docs/PHASE42-INSTRUMENT-CAPTURE-PROTOCOL.md) provides the seven-channel raw CSV schema, source-file SHA256 and instrumentation/serial/provenance requirements, mechanical and electrical safety prerequisites, calibration and holdout design, and a quarantine importer. User-supplied or synthetic CSV can be internally checked but **cannot itself be independently authenticated as physical experiment evidence**. The report explicitly records zero real matched fan sensor measurements, no physical qualification, and no claim of a real-world build-success percentage.

## Phase 43 — Source-backed two-cell E91 conditional battery model

[Phase43 published-manufacturer conditional battery calculations](docs/PHASE43-E91-BATTERY-CONDITIONAL-MODEL.md) implement and independently check hypothetical two-series-cell voltage drop, electrical terminal power and internal dissipation across a fixed current sweep. Manufacturer fresh-cell ratings are not measured pack OCV, load feasibility, runtime, aging or calibration; Phase42 submitted files remain quarantined. Actual physically qualified battery specimens and matching fan readings = **zero**.

## Phase 44 — Conditional copper wire loop and connector loss model

[Phase44 two-wire source geometry and resistance calculations](docs/PHASE44-COPPER-WIRE-CONTACT-LOSSES.md) bound illustrative copper temperature-dependent resistance, AWG24 area, round-trip harness voltage drop, Joule heating and assumed contacts, with independent arithmetic tests. Actual conductor length/part, terminal contact resistance, insulation temperature rating, safe ampacity and real hardware measurements are **unknown** and cannot be inferred from formulas alone.

## Phase 45 — Published brushed motor endpoints and coupled stopped-rotor load hypothesis

[Phase45 Pololu 1592 conditional motor and source circuit](docs/PHASE45-MOTOR-SOURCE-CHARACTERIZATION.md) interpolates two approximate manufacturer motor speed/torque/current endpoints at fixed 3 V, then computes a strictly hypothetical stopped-rotor current through an E91 battery-pair, AWG24 wire loop and assumed contacts. Independent Kirchhoff checks verify voltage balance. **No real motor, wiring harness, battery, fan torque curve, startup behavior or physical safety has been measured or approved.** Neither manufacturer data nor the modeled current is a physical build success rate.

## Phase 46 — dimensionless fan-load similarity, no fabricated impeller

[Source-bound ideal fan affinity ratios](docs/PHASE46-DIMENSIONLESS-FAN-AFFINITY.md) compute *normalized* flow, pressure, power and torque ratios for assumed dynamically similar operating conditions. No selected impeller, pressure-flow curve, measured torque coefficient, safe shaft speed, containment, or actual airflow is known. Fan hardware physical qualification remains UNKNOWN.

## Phase 47 — Conditional coupled electrical, rotational and thermal energy

[Phase47 source-locked implicit midpoint reference](docs/PHASE47-COUPLED-ENERGY-CONSERVATION.md) combines an assumed battery, copper wire/contact loss, a manufacturer endpoint-derived ideal brushed DC motor and **hypothetical** quadratic fan load. Strict numerical tests require energy conservation and expose disagreement among approximate manufacturer motor points. Actual rotor inertia, fan torque coefficient, thermal constants, safety/containment and physical whole-system qualification remain UNKNOWN.

## Phase 48 — Independent whole-system numerical comparison and real-validation gating

[Phase48 Python RK4 vs JavaScript midpoint whole-system audit](docs/PHASE48-WHOLE-SYSTEM-INDEPENDENT-MODEL-AUDIT.md) evaluates five source-scoped hypothetical fan and battery load conditions using separate numerical implementations, energy conservation, frozen Git source manifests and ten explicit outstanding *real* physical validation gates. Numerical agreement is not hardware qualification: no independently verified whole-system fan recordings, actual impeller safe speed or build-success percentage exists.

## Phase 49 — Identifiability before calibration

[Phase49 structural identifiability and synthetic train/holdout](docs/PHASE49-IDENTIFIABILITY-AND-CALIBRATION.md) proves that a fixed-source stopped-motor current equation with only total series voltage/current identifies only aggregate resistance (Jacobian rank 1), **not** separate battery, harness, and motor resistances. Its ideal train/holdout data are marked entirely synthetic; no matching actual fan hardware or physically calibrated parameters are inferred.

## Phase 50 — Assumption-defined uncertainty interval and physical holdout validation gate

[Phase50 deterministic parameter interval calculations](docs/PHASE50-UNCERTAINTY-AND-HOLDOUT.md) propagate *hypothetical* source resistance bounds to current/terminal-voltage ranges with strict independent mathematics. No statistical distribution, physical prediction interval or hardware success percentage is inferred. Device-level holdout label overlap is detected, but claimed hardware IDs and instrument data remain unverified; no physical fan has been validated.

## Phase 51 — Conditional correlated-fault logic without invented hardware reliability

[Phase51 eight-case failure-mode and correlation audit](docs/PHASE51-RELIABILITY-FAULT-ANALYSIS.md) checks ideal open circuits, stopped rotor, hypothetical degraded contacts, stuck sensors and impeller hazards, with symbolic OR/AND/common-cause dependencies. Fault-injection results come from conditional mathematics and declared scenarios only; **no real fault frequency, qualified sensor detection, safe RPM, operating lifetime, manufacturing yield or physical build-success probability** is available without actual source-matched hardware tests.

## Phase 52 — Source-matched reference-system engineering release gates

[Phase52 reference-system safety and qualification audit](docs/PHASE52-REFERENCE-QUALIFICATION.md) implements 12 physical-evidence requirements and independently checks upstream source reports. No actual approved battery–motor–impeller assembly or calibrated fan data exists, so the software issues explicit **NO-GO for physical operation**, not a numerical manufacturing probability.

## Phase 53 — SKY130 open experimental PDK signoff readiness

[Phase53 foundry-signoff coverage and source-audited open EDA flow](docs/PHASE53-SKY130-SIGNOFF-READINESS.md) distinguishes the previously verified experimental KLayout DRC/LVS and Yosys equivalence workflows from a foundry-approved production signoff. Ten independent acceptance requirements remain unverified. SkyWater's public open PDK is an experimental preview; no signed mask record, fabricated ALU die or physical yield evidence exists.

## Phase 54 — Prospective source-locked ALU lab acquisition handoff

[Phase54 blind physical ALU input-only lab bundle](docs/PHASE54-PHYSICAL-ALU-PROTOTYPE-ACQUISITION.md) reproduces the original 1,024 source-aligned stimulus vectors and 48 planned blind-study sessions (8 prospective dies and 49,152 planned reads), while separating the expected-output answer key from lab-facing inputs. No fabricated silicon, foundry source/mask approval, raw calibrated physical observations, or manufacturing-success percentage exists: unreviewed lab data remains quarantined.

## External physical validation and independent review handoff

The integrated research software has passed source CI, but **physical validation and independent certification are not complete**. To generate a traceable request for qualified external labs and reviewers (without fabricated results), run `node scripts/external-qualification-run.mjs` and `node scripts/external-qualification-strict.mjs`. Review the fan's 12 safety/measurement gates, original ALU 8-die/48-session prospective study, and external review roles in [External Qualification Handoff](docs/EXTERNAL-QUALIFICATION-HANDOFF.md). Physical experiments must not begin without independent safety approval; success probability remains unknown.
