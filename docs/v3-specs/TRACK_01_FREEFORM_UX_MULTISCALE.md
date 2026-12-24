# Track 1 Spec — Unrestricted Freeform 3D/2D Invention UX & Multi-Scale Closure (`V3-007` – `V3-014`)

**Wave:** Wave 1 | **Primary Folders:** `apps/electrophysics-3d/src/bays/cad/`, `apps/electrophysics-3d/src/ui/`, `apps/electrophysics-3d/src/state/`, `crates/ep-kernel/src/`
**Reference Benchmark Domain:** Interactive digital/circuit schematic & freeform authoring workbenches.

---

## TODO V3-007 — Unrestricted Freeform Placement, Pin Wiring & Bus Routing Across All Studios

* **Target Folders/Files:** `apps/electrophysics-3d/src/bays/cad/freeformScratchpadModel.mjs`, `apps/electrophysics-3d/src/ui/cad/FreeformScratchpadPanel.tsx`, `apps/electrophysics-3d/src/state/store.ts`, `apps/electrophysics-3d/src/state/history.js`.
* **Governing Data & Graph Model:**
  * Represent every studio design as a typed hypergraph $G = (C, P, N, B)$ where $C$ are component instances (builtin or user-invented), $P$ are typed pins (`electrical`, `logic[width, radix]`, `thermal`, `mechanical`, `quantum_rf`, `acausal[domain]`), $N$ are electrical/signal nets (hyperedges over compatible pins), and $B$ are multi-bit named buses (`data[7:0]`, sliceable `data[3:0]`).
  * Enforce pin-domain type compatibility and bus width matching at wire creation time.
* **Major & Minor Details:**
  * Remove fixed-catalog lock-in: allow users to create custom component templates on the fly (arbitrary pin count, pin names, SI parameters, governing equations or HDL/SPICE/QASM backing).
  * Orthogonal + rubber-band Manhattan wire editing, grid snap toggle, multi-select copy/paste/rotate/mirror, and full transactional undo/redo (`history.js`).
* **Hard Invariants:**
  * Every placed/wired graph compiles deterministically into a valid backend input payload (`ep-circuit`, `ep-logic`, `ep-pcb`, `ep-chip`, `ep-quantum`, or `acausal_dae`) without silent dropped pins.
  * Undo followed by Redo produces bit-identical serialized graph state.
* **Fail-Closed Negative Controls:**
  * Connecting incompatible pin domains (e.g., `quantum_rf` directly to `logic[8]`), width mismatch (`bus[7:0]` -> `pin[3:0]` without explicit slicer), or floating required power/ground pins surfaces explicit inline ERC diagnostics.
* **Quantitative Acceptance Oracles:**
  * Automated Node + Playwright tests placing, wiring, editing, undoing, and live-simulating novel custom circuits across all 5 studios (0 presets used).

---

## TODO V3-008 — User-Defined Hierarchical Subcircuits & Reusable Custom Macros

* **Target Folders/Files:** `apps/electrophysics-3d/src/bays/cad/componentInventionModel.mjs`, `apps/electrophysics-3d/src/ui/cad/ComponentInventionStudioPanel.tsx`, `apps/electrophysics-3d/src/bays/cad/freeformScratchpadModel.mjs`.
* **Governing Graph & Compilation Model:**
  * Hierarchical DAG of subcircuit definitions $M_i = (\text{ports}_i, \text{params}_i, G_i)$ with parameterized instantiation and deterministic topological flattening (`flatten(root)` -> unique hierarchical net names `U1/U2/net_a`).
  * Cycle detection via DFS three-color marking (reject recursive self-instantiation $A \to B \to A$ fail-closed).
* **Major & Minor Details:**
  * Auto-generate 2D schematic symbol (left inputs, right outputs, top/bottom power/control), 3D parametric package/block mesh, and domain export (`.SUBCKT` for SPICE, `module` for Verilog, composite block for acausal DAE, gate macro for OpenQASM).
  * Parameter overrides per instance (e.g., `W_um`, `R_ohm`, `WIDTH`) propagated during flattening.
* **Hard Invariants:**
  * Flattening a hierarchical design produces the exact same simulation result as the manually flattened equivalent (`< 1e-12` difference).
* **Fail-Closed Negative Controls:**
  * Circular hierarchy, duplicate port names, or missing required parameter values refused with exact path trace.
* **Quantitative Acceptance Oracles:**
  * Build a 4-bit ripple adder from 4 user-created 1-bit full-adder subcircuits (each from 2 half-adders), simulate live, and verify all $2^9 = 512$ input vectors match exact arithmetic.

---

## TODO V3-009 — Wire Every V2 & V3 Kernel Engine into Interactive Workbench Panels

* **Target Folders/Files:** `apps/electrophysics-3d/src/ui/logic/`, `apps/electrophysics-3d/src/ui/soc/`, `apps/electrophysics-3d/src/ui/board/`, `apps/electrophysics-3d/src/ui/quantum/`, `apps/electrophysics-3d/src/ui/cad/`, `apps/electrophysics-3d/src/desktop/kernelClient.ts`.
* **Governing UI-to-Kernel Closure Contract:**
  * Wire all 11 previously unwired V2 engines (`rtlCompile`, `accelPipeline`, `busFabricDebug`, `pnsRoute`, `drcConstraints`, `quantumTranspile`, `quantumTrajectory`, `qecDemDecode`, `quantumCalibrationFt`, `acausalDaeCompile`, `fmiCoSim`) into live studio panels with real code/equation/netlist editors, waveform/table/chart visualizers, and starter templates that users can freely edit.
* **Hard Invariants:**
  * Zero dead `LivePayload` variants: an automated AST/grep test verifies every V2/V3 `LivePayload` variant in `crates/ep-kernel/src/live.rs` is invoked by at least one live UI panel in `apps/electrophysics-3d/src/`.
* **Fail-Closed Negative Controls:**
  * Kernel refusals (`admitted: false`) render clearly inside the active panel with exact refusal reason and offending line/parameter — never silently swallowed or replaced by mock data.
* **Quantitative Acceptance Oracles:**
  * Playwright E2E suite typing custom Verilog, custom acausal equations, custom OpenQASM/DEM text, and custom PCB rules into the UI and verifying live WASM responses.

---

## TODO V3-010 — Live Hierarchical Multi-Scale Net/Port Graph & Bidirectional Solver Handoff

* **Target Folders/Files:** `apps/electrophysics-3d/src/bays/cad/multiScaleDrilldownModel.mjs`, `apps/electrophysics-3d/src/ui/cad/MultiScaleBreadcrumbBar.tsx`, `crates/ep-kernel/src/live.rs`.
* **Governing Multiphysics Coupling Law:**
  * Replace static `NET_MAPPING_TABLE` with a live multi-scale boundary graph linking `System <-> PCB <-> Package <-> Die/QPU <-> Device/Gate`.
  * At every scale boundary $B_{k \leftrightarrow k+1}$, enforce conservation of port variables:
    * Electrical: $V_{\text{upper}} = V_{\text{lower}} + Z_{\text{pkg}}(\omega) I_{\text{port}}$, $\sum I = 0$.
    * Thermal: $T_{\text{lower}} = T_{\text{upper}} + R_{\text{th,int}} Q_{\text{flux}}$, $Q_{\text{die}} = \sum P_{\text{dev}}$.
    * Timing: $t_{\text{arr,board}} = t_{\text{arr,die}} + t_{\text{io}} + t_{\text{flight,trace}}$.
* **Major & Minor Details:**
  * Drilling down from a PCB IC U1 to its Silicon Die automatically passes U1's solved rail voltage, load capacitance, and ambient board temperature into the die solver; stepping back up updates U1's actual power dissipation and pin timing on the PCB.
* **Hard Invariants:**
  * Boundary power/current mismatch across any active scale handoff $< 10^{-6}$ relative error (or explicit convergence warning if not yet re-solved).
* **Fail-Closed Negative Controls:**
  * Unmapped ports or stale cross-scale boundary values are explicitly flagged `BOUNDARY_STALE` — never silently treated as converged.
* **Quantitative Acceptance Oracles:**
  * End-to-end test drilling `Board -> Package -> Silicon Die -> MOSFET` on a live design, modifying transistor width $W$, re-solving, and observing updated board power & temperature upon stepping back up.

---

## TODO V3-011 — Bidirectional 2D Schematic, 3D Geometry & Physical Mask Synchronization

* **Target Folders/Files:** `apps/electrophysics-3d/src/bays/board/schematicSync.js`, `apps/electrophysics-3d/src/ui/board/PcbEditorPanel.tsx`, `apps/electrophysics-3d/src/bays/silicon/directEditing.ts`, `apps/electrophysics-3d/src/world.ts`.
* **Governing Synchronization Model:**
  * Single canonical netlist/geometry store with deterministic incremental diffing (`Schematic <-> PCB Copper/Footprints <-> 3D Scene` and `Transistor Schematic <-> Silicon Mask Polygons <-> 3D Die`).
  * Live ratsnest (Minimum Spanning Tree per net) and real-time geometric/electrical ERC updates on every edit.
* **Hard Invariants:**
  * Cross-probing: clicking a net/component in 2D schematic highlights the exact traces/polygons in 2D layout and exact meshes in 3D within 1 frame.
* **Fail-Closed Negative Controls:**
  * Forward/backward annotation detects orphaned footprints, renamed nets, and short-circuit overlaps immediately.
* **Quantitative Acceptance Oracles:**
  * E2E round-trip adding a resistor/net in schematic -> verifying ratsnest + 3D mesh creation -> routing trace -> verifying ERC=0.

---

## TODO V3-012 — Live Digital Hazard/Glitch/Oscillation Visualizer & Interactive Truth-Table/FSM Synthesizer

* **Target Folders/Files:** `crates/ep-kernel/ep-logic/src/engine.rs`, `apps/electrophysics-3d/src/ui/logic/LogicStudio.tsx`, `apps/electrophysics-3d/src/ui/logic/LogicHdlTimingPanel.tsx`.
* **Governing Math & Digital Timing Physics:**
  * Track inertial vs. transport gate delays $(t_{pLH}, t_{pHL})$ per gate to detect **static-1**, **static-0**, and **dynamic hazards** (glitches narrower than clock period) plus zero-delay / finite-delay combinational oscillation loops via cycle detection and event-rate bounding.
  * Exact Boolean & multi-radix minimization: Quine-McCluskey prime implicant extraction + Petrick's method for exact minimal SOP/POS (with Espresso-style heuristic fallback above 12 variables).
  * Interactive Moore/Mealy FSM state-graph editor compiling directly to minimized next-state/output logic + synthesizable Verilog-2005.
* **Hard Invariants:**
  * Synthesized circuit truth table MUST match user-specified truth table on 100% of specified minterms (ignoring don't-cares).
  * Combinational oscillation loops terminate deterministically with an explicit `OSCILLATION_DETECTED` diagnostic rather than hanging the event loop.
* **Fail-Closed Negative Controls:**
  * Conflicting FSM transitions on identical input predicates refused before synthesis.
* **Quantitative Acceptance Oracles:**
  * Unit + UI tests verifying detection of textbook static-1 hazard ($Y = A\bar{B} + BC$), ring-oscillator detection, exact minimization of 4-variable Karnaugh functions, and Moore traffic-controller FSM synthesis to Verilog + passing simulation.

---

## TODO V3-013 — One-Click Multi-Domain Stress Campaign & 3D Fault Pinpointing

* **Target Folders/Files:** `apps/electrophysics-3d/src/bays/cad/stressPinpointModel.mjs`, `apps/electrophysics-3d/src/ui/cad/BuildConfidencePanel.tsx`, `crates/ep-kernel/ep-core/src/yield_report.rs`, `crates/ep-kernel/src/live.rs`.
* **Governing Statistical & Physics Model:**
  * One-click stress campaign executes coupled PVT/thermal/SOA/SI-PI/timing/QEC corners on the user's *active arbitrary design* (never a hardcoded demo).
  * Computes exact **Wilson 95% binomial confidence interval** for survival fraction $\hat{p} = k/n$:
    $$p_{\pm} = \frac{\hat{p} + \frac{z^2}{2n} \pm z\sqrt{\frac{\hat{p}(1-\hat{p})}{n} + \frac{z^2}{4n^2}}}{1 + \frac{z^2}{n}}, \quad z = 1.95996398454$$
  * Attributes every failure trial to exact `(domain, component_id, net_id, physical_mechanism, margin_delta)` and maps it to 3D fault beacons + camera focus targets.
* **Hard Invariants:**
  * `ValidationTier` MUST remain `MODEL_PREDICTED_PRE_HARDWARE` unless backed by a verified SHA-256 physical calibration manifest.
  * Unmodeled failure mechanisms (e.g., mechanical shock, cosmic SEU, assembly solder voids) are always explicitly listed in `unmodeledRisks`.
* **Fail-Closed Negative Controls:**
  * `n == 0` or any uncharacterized device sets build confidence to `UNKNOWN` (`INSUFFICIENT_MODEL_DATA`), never `100%`.
* **Quantitative Acceptance Oracles:**
  * Over-voltaging a user MOSFET above 1.95 V SKY130 SOA or exceeding copper ampacity immediately drops live Build Success %, flags the exact component ID in 3D, and restores survival when the user fixes the design.

---

## TODO V3-014 — Deterministic `.eplab` Project Archive, Structural Diff & Evidence Dossier Export

* **Target Folders/Files:** `apps/electrophysics-3d/src/state/project.js`, `apps/electrophysics-3d/src/state/experimentBundle.js`, `apps/electrophysics-3d/src/ui/cad/BundleExporter.tsx`.
* **Governing Integrity Model:**
  * Canonical JSON key-sorted archive with per-artifact SHA-256 manifest covering schematics, layouts, equations, solver options, PRNG seeds, and `PhysicsBuildSuccessReport`.
  * Structural diff engine comparing two `.eplab` archives across components, nets, parameters, layout deltas, and build-success margin shifts.
* **Hard Invariants:**
  * Save -> reload -> re-simulate produces bit-identical waveform/report hashes.
* **Fail-Closed Negative Controls:**
  * Tampering a single byte of any archived file or manifest fails import with exact SHA-256 mismatch diagnostics.
* **Quantitative Acceptance Oracles:**
  * Automated archive round-trip, tamper-rejection, and structural diff tests across all 5 studios.