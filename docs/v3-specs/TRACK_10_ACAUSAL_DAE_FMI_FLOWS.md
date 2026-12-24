# Track 10 Spec — Sovereign Acausal Multiphysics Language, Symbolic DAE Compiler & Co-Simulation (`V3-084` – `V3-089`)

**Wave:** Wave 4 | **Primary Crates:** `crates/ep-kernel/ep-circuit/src/acausal_dae.rs`, `crates/ep-kernel/ep-mixed/src/`, `crates/ep-kernel/src/fmi_cosim.rs`, `crates/ep-kernel/src/sidecar_gate.rs`
**Reference Benchmark Domain:** Acausal physical-equation compilers, hybrid index-reduction DAE solvers, FMI 2.0/3.0 co-simulation, and resumable multi-domain flow orchestrators.

---

## TODO V3-084 — Sovereign Acausal Multiphysics Modeling Language & Unit-Checked Connectors

* **Target Folders/Files:** `crates/ep-kernel/ep-circuit/src/acausal_dae.rs`, `crates/ep-kernel/ep-circuit/src/acausal_lang.rs` *(new)*, `crates/ep-kernel/ep-circuit/src/invention_engine.rs`.
* **Governing Modeling & Conservation Physics:**
  * Full hierarchical acausal block language supporting parameterized submodels, `connect(a, b)` conservation wiring, vector/array variables and equations (`for i in 1..N`), conditional equations, and hybrid discrete-continuous events (`when expr then reinit(x, expr_new)`).
  * **7 Conservation Connector Domains** (effort / across variable $e$, flow / through variable $f$, instantaneous power $P = e \cdot f$ in Watts):
    1. Electrical: $(V, I)$ [V, A]
    2. Thermal: $(T, \dot{Q})$ [K, W]
    3. Mechanical Translational: $(v, F)$ or $(x, F)$ [m/s or m, N]
    4. Mechanical Rotational: $(\omega, \tau)$ or $(\theta, \tau)$ [rad/s or rad, N·m]
    5. Hydraulic / Fluid: $(p, \dot{V})$ [Pa, m³/s]
    6. Magnetic: $(\mathcal{F}_m, \dot{\Phi})$ [A, V]
    7. Optical: $(P_{\text{opt}}, \phi_{\text{opt}})$ [W, rad]
  * **Compile-Time SI Dimensional Checker:** Infer exact 7-exponent SI dimension vectors (`ep_core::units` / `Dim`) across every equation, `der(...)` ($\div \text{s}$), and `connect(...)` node.
* **Hard Physical Invariants:**
  * Every `connect(...)` node enforces exact equal effort ($e_1 = e_2 = \dots = e_k$) and zero net flow ($\sum_k f_k = 0$); dimensional mismatch (e.g., adding Volts to Amperes or applying `exp(V)` to non-dimensionless argument) refused at compile time.
* **Fail-Closed Negative Controls:**
  * Non-square systems ($N_{\text{eq}} \ne N_{\text{var}}$), undeclared connectors, or cross-domain `connect(electrical, thermal)` refused with exact line/equation diagnostics.
* **Quantitative Acceptance Oracles:**
  * Compiles and simulates multi-domain DC motor (electrical + rotational + thermal winding), bouncing ball with `when`/`reinit`, and hydraulic-mechanical actuator matching analytic trajectories `< 1e-6`.
* **Arbitrary-Input UI/CLI/IPC Wiring:**
  * Live acausal code/block editor in Multiphysics Studio + `LivePayload::AcausalDaeCompile` + `ep-kernel-cli`.

---

## TODO V3-085 — Scalable Symbolic DAE Compilation (Alias Elimination, Dynamic Dummy Derivatives & Sparse Jacobian Codegen)

* **Target Folders/Files:** `crates/ep-kernel/ep-circuit/src/acausal_dae.rs`, `crates/ep-kernel/ep-circuit/src/dae_codegen.rs` *(new)*.
* **Governing Symbolic & Graph Algorithms:**
  * **Alias Elimination:** Collapse trivial connection equations ($x = y$, $x = -y$, $x = c$) via weighted union-find before Pantelides matching to shrink system dimension by 30%–70%.
  * **Dynamic Dummy Derivatives (Mattsson–Söderlind):** Maintain candidate dynamic-state pivot sets for each differentiated constraint block and pivot dynamically at runtime whenever the active dummy-derivative Jacobian submatrix condition number exceeds threshold (eliminating coordinate singularities such as pendulum passing through $y = 0$).
  * **Minimum-Feedback-Set Tearing & Sparse Analytical Jacobian:** Tarjan BLT causalization + causal tearing on every SCC of size $\ge 2$ + direct symbolic/forward-AD sparse CSR Jacobian assembly (`ep_circuit::sparse`) scaling to 10,000+ equations.
* **Hard Mathematical Invariants:**
  * Dynamic state pivoting preserves exact manifold invariants ($g(\mathbf{x}) = 0$, $\dot{g}(\mathbf{x}) = 0$) continuously across full $360^\circ$ rotations without singular Jacobian failure.
* **Quantitative Acceptance Oracles:**
  * Full $360^\circ$ swinging Cartesian pendulum (crossing $x = 0$ and $y = 0$) runs 10 full revolutions with rod-length drift `< 1e-10` and energy drift `< 1e-6`; 5,000-equation thermal-electrical ladder compiles in `< 200 ms` native.

---

## TODO V3-086 — Stiff Hybrid DAE & Consistent Initialization Runtime (Variable-Order BDF & Radau IIA)

* **Target Folders/Files:** `crates/ep-kernel/ep-circuit/src/dae_runtime.rs` *(new)*, `crates/ep-kernel/ep-circuit/src/acausal_dae.rs`.
* **Governing Numerical DAE Integrators:**
  * **3-Stage 5th-Order Implicit Radau IIA** (L-stable, stiffly accurate for Index-1/2/3 DAEs) + variable-order **BDF-1..5** with scaled WRMS error control and sparse Newton iteration.
  * **Nonlinear Consistent Initialization:** Solve initial equations $F(0, \mathbf{x}_0, \dot{\mathbf{x}}_0) = 0$ jointly with user initial conditions and Pantelides hidden constraints before $t = 0^+$, flagging over-/under-constrained initial conditions fail-closed.
  * **Hybrid Root-Finding Event Iteration:** Bracket zero-crossings $z_j(t) = 0$ via Illinois/Brent root finder to `< 1e-12 s`, apply `when`/`reinit` state jumps, and re-solve consistent algebraic initialization immediately after every discrete event.
* **Hard Physical Invariants:**
  * Zero drift off algebraic constraint manifolds; exact event-ordering determinism across native and WASM.
* **Quantitative Acceptance Oracles:**
  * Passes Robertson stiff chemical kinetics ($t \in [0, 10^{11}]$), Index-3 pendulum, and bouncing-ball/switched-converter hybrid benchmarks with verified $O(h^5)$ Radau IIA convergence.

---

## TODO V3-087 — Full FMI 2.0 & FMI 3.0 Co-Simulation + Model Exchange Bridge

* **Target Folders/Files:** `crates/ep-kernel/src/fmi_cosim.rs`, `crates/ep-kernel/src/fmi3.rs` *(new)*, `crates/ep-kernel/src/bin/ep-kernel-cli.rs`.
* **Governing FMI Standards:**
  * Full XML export/import and runtime state machine for **FMI 2.0** and **FMI 3.0** (`<Float64>`, `<Int32>`, `<Boolean>`, `<Clock>`, directional derivatives, clocks/events, `ModelExchange` and `CoSimulation` interfaces).
  * **Coupled Multi-FMU Master Algorithm:** Support Jacobi, Gauss–Seidel, and **Jacobian-assisted implicit waveform relaxation** with rollback/step-rejection (`fmi2GetFMUstate`/`fmi2SetFMUstate` semantics) for algebraic loops across coupled FMUs without instability.
* **Hard Invariants:**
  * Strict FMI state-machine enforcement (out-of-order calls refused fail-closed); exact XML schema round-trip with SHA-256 manifest sealing.
* **Quantitative Acceptance Oracles:**
  * Coupled 3-FMU electro-thermal-mechanical system with stiff algebraic feedback loop converges cleanly via implicit master rollback matching monolithic DAE reference to `< 1e-5`.

---

## TODO V3-088 — Resumable Multi-Domain Flow & Artifact-Caching Engine

* **Target Folders/Files:** `crates/ep-kernel/src/flow_engine.rs` *(new)*, `crates/ep-kernel/src/batch_runner.rs`, `crates/ep-kernel/src/rtl_to_gds.rs`.
* **Governing Workflow & Caching Architecture:**
  * Typed DAG workflow engine (`Flow -> Step -> State -> Metrics`) spanning all 6 lifecycle domains (Silicon, Logic, SoC, PCB, Quantum, FullSystem).
  * Content-addressed SHA-256 artifact cache: `cache_key = SHA256(step_version || canonical_inputs || config_json)` skipping unchanged upstream stages deterministically while invalidating downstream steps automatically on any input byte change.
  * Automatic **metric-regression diffing** comparing `current_run.metrics.json` against pinned baseline tolerances (`WNS`, `area`, `DRC`, `power`, `XEB fidelity`, `Build Success %`).
* **Hard Invariants:**
  * Cached replay produces bit-identical output artifacts and metrics as a cold full rebuild; any step failure halts dependent downstream steps fail-closed with full diagnostic state snapshot.
* **Quantitative Acceptance Oracles:**
  * End-to-end 6-step RTL-to-GDS + PEX + STA flow runs cold, replays from cache in `< 10 ms`, and selectively re-runs only downstream steps when a timing constraint changes.

---

## TODO V3-089 — Hardened SHA-256-Sealed Local Verification Adapter Framework

* **Target Folders/Files:** `crates/ep-kernel/src/sidecar_gate.rs`, `crates/ep-kernel/src/bin/ep-kernel-cli.rs`.
* **Governing Security & Interoperability Contract:**
  * Generalize `sidecar_gate.rs` into a strictly optional, zero-vendor-lock-in desktop cross-verification adapter over neutral open interchange files (SPICE `.cir`, Verilog `.v`, GDSII `.gds`, Touchstone `.sNp`, FMI `.xml`, `.dem`).
  * Enforce mandatory cryptographic pre-execution checks: manifest SHA-256 seal verification, live on-disk executable SHA-256 match, allowlisted CLI argument prefix, wall-clock timeout termination, isolated temp sandbox directory, and SHA-256 output capture.
  * On `wasm32`, always fails closed cleanly without breaking browser builds.
* **Hard Security Invariants:**
  * Zero shell string interpolation (`Command::new(exe).args(...)` only); tampered manifests, hash-mismatched binaries, disallowed arguments, or timed-out processes are refused/killed fail-closed.
* **Quantitative Acceptance Oracles:**
  * Passes full positive + adversarial security suite (tampered seal, swapped binary, injected arg, timeout kill) on both Windows and Linux CI.