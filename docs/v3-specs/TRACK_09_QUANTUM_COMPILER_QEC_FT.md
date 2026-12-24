# Track 9 Spec — Quantum Compilation, High-Throughput Simulation, QEC & Fault-Tolerant Architecture (`V3-075` – `V3-083`)

**Wave:** Wave 3 | **Primary Crate:** `crates/ep-kernel/ep-quantum/src/`
**Reference Benchmark Domain:** Industrial quantum DAG transpilers, SIMD/GPU statevector & tensor-network simulators, stabilizer/DEM QEC engines, MWPM/BP+OSD decoders, and compiled fault-tolerant resource estimators.

---

## TODO V3-075 — Sovereign Quantum Circuit IR, Symbolic Parameters & Dynamic Control Flow

* **Target Folders/Files:** `crates/ep-kernel/ep-quantum/src/circuit_ir.rs` *(new)*, `crates/ep-kernel/ep-quantum/src/qasm.rs`, `crates/ep-kernel/ep-quantum/src/openpulse.rs`.
* **Governing IR & Standards Semantics:**
  * Unified DAG & hierarchical control-flow quantum IR supporting:
    * Arbitrary qubit/qudit registers, classical bit/int/float registers, symbolic parameter expressions ($\theta + 2\phi$, $\pi/8$) with late binding & analytical parameter-shift/adjoint derivatives.
    * Mid-circuit measurements, reset, classical Boolean/arithmetic expressions, dynamic `if`/`else`, `for`/`while` loops, `switch`, barriers, and custom gate/subroutine definitions.
    * Lossless **OpenQASM 2.0**, **OpenQASM 3.0**, and **OpenPulse** parser, validator, and printer.
* **Hard Invariants:**
  * Parse -> IR -> Print -> Re-parse round-trip preserves exact gate sequence, qubit/clbit wiring, symbolic angles, and control-flow AST.
* **Fail-Closed Negative Controls:**
  * Out-of-bounds qubit/clbit index, duplicate qubit operand in a multi-qubit gate (`cx q[0], q[0]`), or undeclared gate/symbol refused with exact `(line, col)` diagnostics.
* **Quantitative Acceptance Oracles:**
  * Round-trips teleportation (mid-circuit feed-forward), repeat-until-success loops, parameterized QAOA/VQE circuits, and 50-qubit QFT OpenQASM 3.0 benchmarks.

---

## TODO V3-076 — Hardware-Aware Quantum Layout, Routing & Exact Unitary Synthesis

* **Target Folders/Files:** `crates/ep-kernel/ep-quantum/src/dag_transpiler.rs`, `crates/ep-kernel/ep-quantum/src/unitary_synth.rs` *(new)*.
* **Governing Compilation & Synthesis Algorithms:**
  * **Layout:** Exact subgraph isomorphism (**VF2 / VF2++**) scored by calibrated physical gate & readout fidelities, falling back to multi-trial noise-aware bidirectional **SABRE** layout + lookahead SWAP routing over arbitrary coupling graphs (grid, heavy-hex, all-to-all, neutral-atom zoned).
  * **Exact & Approximate Synthesis:**
    * 1-qubit optimal Euler decomposition (`ZYZ`, `ZXZ`, `XYX`, `RZ-SX-RZ`) + consecutive 1-qubit gate fusion.
    * 2-qubit **KAK / Cartan Weyl-chamber decomposition** synthesizing arbitrary $U \in SU(4)$ into $\le 3$ CNOT/CZ/iSWAP/$\sqrt{\text{iSWAP}}$ gates (exact 0/1/2/3 entangling-gate optimality).
    * **Clifford Synthesis** (Bravyi–Maslov / greedy tableau synthesis) and discrete **Clifford+T** synthesis (**Ross–Selinger** gridsynth + **Solovay–Kitaev**) targeting arbitrary $\varepsilon$-precision.
    * Commutative cancellation, inverse cancellation, and 2-qubit peephole consolidation.
* **Hard Mathematical Invariants:**
  * Compiled circuit unitary $U_{\text{out}}$ equals original unitary $U_{\text{in}}$ up to global phase and final qubit permutation ($\|U_{\text{out}} - e^{i\phi} P U_{\text{in}}\|_F < 10^{-11}$ for exact passes; $\le \varepsilon$ for Clifford+T).
  * Every 2-qubit gate in the output lies strictly on an edge of the target hardware coupling map.
* **Quantitative Acceptance Oracles:**
  * Compiles 20-qubit random circuits and QFT onto heavy-hex and 2D grid graphs reducing 2Q gate count by `>= 25%` vs. naive routing with 100% unitary equivalence verified on $n \le 10$ test circuits.

---

## TODO V3-077 — High-Performance SIMD/Parallel Statevector & Hybrid Schrödinger–Feynman Engine

* **Target Folders/Files:** `crates/ep-kernel/ep-quantum/src/trajectory_sim.rs`, `crates/ep-kernel/ep-quantum/src/statevector_simd.rs` *(new)*.
* **Governing Simulation Algorithms:**
  * **Multi-Qubit Gate Fusion (2Q–6Q):** Greedy topological gate-fuser merging consecutive gates acting on up to $k \in [2, 6]$ qubits into dense $2^k \times 2^k$ fused operators to maximize arithmetic intensity and minimize memory bandwidth.
  * **Cache-Blocked SoA SIMD + Multi-Threaded Kernels:** Structure-of-Arrays `(re[], im[])` statevector updated via cache-friendly low-qubit/high-qubit butterfly loops using `ep_core::compute` parallel threads and native SIMD vectorization.
  * **Hybrid Schrödinger–Feynman Slicing:** Partition large circuits ($n > 28$) across cut 2-qubit gates (Schmidt decomposition $\sum_\alpha c_\alpha A_\alpha \otimes B_\alpha$) to compute exact target bitstring amplitudes with polynomial memory $O(2^{n/2})$.
  * **Noisy Monte Carlo Trajectories:** Kraus-channel quantum jump sampling reusing pre-fused unitary layers with deterministic per-shot PRNG streams.
* **Hard Physical Invariants:**
  * Statevector norm $\big|\langle\psi|\psi\rangle - 1\big| < 10^{-12}$ after 100+ layers; fused execution matches unfused scalar reference to `< 1e-12` amplitude error; hybrid Feynman amplitude matches full statevector on $n = 16$ cut circuits to `< 1e-12`.
* **Quantitative Acceptance Oracles:**
  * Simulates 24–28 qubit random circuits on native desktop cleanly under `NativeDesktop` admission profile and reproduces exact XEB Porter–Thomas distribution.

---

## TODO V3-078 — Tensor-Network MPS / PEPO Quantum Simulator with Truncation Error Bounds

* **Target Folders/Files:** `crates/ep-kernel/ep-quantum/src/mps.rs`.
* **Governing Tensor-Network Math:**
  * Canonical-form **Matrix Product State (MPS)** $|\psi\rangle = \sum_{s_1 \dots s_n} A^{[1]s_1} \Lambda^{[1]} A^{[2]s_2} \dots A^{[n]s_n} |s_1 \dots s_n\rangle$ with orthogonalization center tracking.
  * Exact SVD two-site gate application (plus SWAP-network routing for non-nearest-neighbor gates), adaptive bond-dimension truncation ($\chi_{\max}$ and singular-value cutoff $\epsilon_{\text{svd}}$), and **exact accumulated truncation fidelity bound**:
    $$F_{\text{trunc}} \ge \prod_{\text{steps } t} \left(1 - \sum_{i > \chi} \lambda_{t,i}^2\right)$$
  * Support **MPO** expectation values $\langle \psi | \hat{H} | \psi \rangle$, exact sampling via left-to-right conditional probabilities, and density-matrix **MPDO / PEPO** noisy evolution.
* **Hard Physical Invariants:**
  * Truncation error bound is always reported honestly alongside results (`exact` when discarded weight is 0; explicit fidelity lower bound whenever $\sum_{i > \chi} \lambda_i^2 > 0$).
* **Quantitative Acceptance Oracles:**
  * Matches exact statevector on 14-qubit circuits to `< 1e-12` when untruncated; simulates 64-qubit GHZ, cluster states, and 1D shallow Ising dynamics in milliseconds with exact expectation values.

---

## TODO V3-079 — Bit-Packed SIMD Stabilizer Tableau & Pauli-Frame QEC Engine

* **Target Folders/Files:** `crates/ep-kernel/ep-quantum/src/qec.rs`, `crates/ep-kernel/ep-quantum/src/qec_dem.rs`, `crates/ep-kernel/ep-quantum/src/tableau_simd.rs` *(new)*.
* **Governing Stabilizer & Frame Math:**
  * **Aaronson–Gottesman Stabilizer Tableau** (destabilizers + stabilizers stored as bit-packed 256-bit aligned words) for exact noiseless reference sampling and deterministic measurement-outcome verification.
  * **Shot-Parallel Bit-Packed Pauli-Frame Simulator:** Propagate $W = 256$ or $1024$ independent noisy shots simultaneously via single-instruction bitwise `XOR`/`AND` updates per Clifford gate, sampling sparse Pauli errors via geometric-skip random variates ($O(p \cdot W)$ rather than $O(W)$).
  * **Full QEC Circuit & DEM Grammar:** Support nested `REPEAT N { ... }`, multi-qubit Pauli-product measurements `MPP`, `DEPOLARIZE1/2`, `PAULI_CHANNEL_1/2`, `CORRELATED_ERROR`/`ELSE_CORRELATED_ERROR`, heralded erasures, `DETECTOR(x,y,t)`, `OBSERVABLE_INCLUDE`, `SHIFT_COORDS`, and exact reverse-frame circuit-to-DEM compiler.
* **Hard Invariants:**
  * Every compiled DEM error probability matches independent Monte Carlo syndrome frequencies within statistical $3\sigma$ bounds; deterministic zero-noise detectors always evaluate to `0` (non-deterministic detector refused fail-closed).
* **Quantitative Acceptance Oracles:**
  * Achieves `>= 10^6` detector-round-samples/sec on native desktop for $d=17$ rotated surface code and matches exact analytical stabilizer correlations 100%.

---

## TODO V3-080 — Production Sparse Blossom, Union-Find & BP+OSD QEC Decoder Suite

* **Target Folders/Files:** `crates/ep-kernel/ep-quantum/src/dem_blossom.rs`, `crates/ep-kernel/ep-quantum/src/qec_decoders.rs` *(new)*.
* **Governing Decoding Algorithms:**
  * **Production Sparse Blossom MWPM:** Separate **Graph Flooder** (growth/shrinkage regions tracked in a monotonic **Radix-Heap** priority queue with $O(1)$ amortized pop for integer-quantized log-likelihood edge weights $w_e = \text{round}(\ln\frac{1-p_e}{p_e})$) from **Alternating-Tree Matcher** (blossom formation, expansion, augmentation, and boundary matching).
  * Support **negative-weight edges** (reweighted via mandatory edge-flip transform), **correlated Y-error reweighting** (two-pass X/Z correlation update), and **heralded erasure weight-zeroing**.
  * **Union-Find (UF) Decoder:** Almost-linear $O(N \alpha(N))$ cluster-growth + peeling decoder for ultra-low-latency hardware-decoder comparison.
  * **BP+OSD Decoder:** Min-sum / log-domain Belief Propagation over Tanner hypergraphs followed by Ordered Statistics Decoding (OSD-0 / OSD-CS) for non-matchable **color codes and qLDPC (bivariate bicycle / hypergraph product) codes**.
* **Hard Mathematical Invariants:**
  * Sparse Blossom MWPM total matching weight equals exact brute-force/dense Edmonds blossom optimal weight on 100% of random odd-cycle, boundary, and negative-weight test graphs (`0` suboptimal matchings).
  * Decoded edge set XORs to exact input syndrome (`H * e_hat == syndrome mod 2`) on 100% of decodable shots.
* **Quantitative Acceptance Oracles:**
  * Scales cleanly to **$d = 50$ rotated surface code** ($> 100,000$ detectors) in native desktop mode with exponential logical-error suppression across $d \in \{3, 5, 7, 11, 17, 25, 39, 50\}$ below threshold, plus verified qLDPC logical error suppression via BP+OSD.

---

## TODO V3-081 — Interactive Spacetime QEC Visualizer & Lattice-Surgery Compiler

* **Target Folders/Files:** `crates/ep-kernel/ep-quantum/src/lattice_surgery.rs` *(new)*, `apps/electrophysics-3d/src/ui/quantum/QuantumFullStackPanel.tsx`.
* **Governing Fault-Tolerance Compilation & Geometry:**
  * **Circuit-Level Graphlike & Hypergraph Distance Verifier:** Compute exact shortest undetected logical error chain (Dijkstra on DEM for matchable codes; SAT/MILP via Track 4 CDCL for small hypergraph codes) to catch hook errors and boundary bugs automatically.
  * **Spacetime Detector-Slice & Error-Chain Inspector:** Export 3D `(x, y, t)` detector coordinates, error edges, and matched correction chains for interactive 3D rendering in Quantum Studio.
  * **Lattice-Surgery & ZX-Calculus Compiler:** Lower logical Pauli-Product Rotations (PPR) and Pauli-Product Measurements (PPM) via Litinski transformation into 3D spacetime lattice-surgery merge/split patch schedules with explicit routing-ancilla and spacetime volume accounting ($V = Q_{\text{patches}} \cdot T_{\text{cycles}}$).
* **Hard Invariants:**
  * Verifies logical stabilizer preservation across every compiled merge/split step via stabilizer-flow checking; rejects any hook error that reduces effective distance below target $d$.
* **Quantitative Acceptance Oracles:**
  * Automatically distinguishes a valid distance-$d$ rotated surface-code CX schedule from a broken hook-error schedule (detecting distance drop $d \to d-1$) and compiles a logical CNOT + T-injection lattice-surgery 3D spacetime volume.

---

## TODO V3-082 — Compiled Fault-Tolerant Subroutine Graph & Fermionic Hamiltonian Costing

* **Target Folders/Files:** `crates/ep-kernel/ep-quantum/src/ft_subroutines.rs` *(new)*, `crates/ep-kernel/ep-quantum/src/fermion_chem.rs` *(new)*, `crates/ep-kernel/ep-quantum/src/calibration_ft.rs`.
* **Governing FT Compilation & Quantum Chemistry Math:**
  * Replace textbook closed-form block formulas with a **typed composable subroutine call-graph compiler**:
    * Arithmetic & oracle primitives: Cuccaro/Gidney ripple/carry-lookahead adders, out-of-place multipliers, comparators, modular arithmetic, unary-iteration & Select-Swap **QROM**, **QSVT** phase-angle polynomials, and amplitude amplification.
    * Exact resource aggregation traversing the compiled call graph (`T`, `Toffoli`, `Clifford`, `Rotation`, active + borrowed + dirty ancilla qubits, T-depth, active spacetime volume) with **small-instance classical/statevector verification** proving every subroutine computes the exact mathematical function.
  * **Fermionic-to-Qubit & Chemistry Resource Engine:** Implement second-quantized fermionic operators, **Jordan–Wigner** and **Bravyi–Kitaev** mappings, 1-norm $\lambda$ calculation, **Double Factorization (DF)** & **Tensor Hypercontraction (THC)** integral compression, and rigorous commutator Trotter error bounds.
* **Hard Invariants:**
  * Every compiled arithmetic/QROM/chemistry subroutine passes exact truth-table or matrix verification on small widths ($n \le 8$) before extrapolating resource graphs to large widths ($n = 64, 2048$).
* **Quantitative Acceptance Oracles:**
  * Verifies exact Gidney-adder Toffoli count ($n - 1$ Toffolis) and exact JW/BK mapping of $\text{H}_2$ and $\text{LiH}$ molecular Hamiltonians (ground-state energy matching exact FCI diagonalization to `< 10^{-8}` Ha).

---

## TODO V3-083 — Joint Physical-to-Logical Fault-Tolerant Architecture Optimizer

* **Target Folders/Files:** `crates/ep-kernel/ep-quantum/src/ft_architecture.rs`, `crates/ep-kernel/ep-quantum/src/calibration_ft.rs`.
* **Governing Joint Physical-Logical Optimization:**
  * Couple compiled algorithm resource graphs (`V3-082`), lattice-surgery spacetime schedules (`V3-081`), decoder throughput/latency (`V3-080`), bottom-up physical gate noise (`V3-073`), and dilution cryostat cooling power (`V3-032`) into a joint constrained optimizer:
    * Choose optimal code distance $d$, magic-state factory topology (**magic-state cultivation** vs. 15-to-1 / 20-to-4 distillation), number of parallel factories, and algorithmic error budget split ($\varepsilon_{\text{total}} = \varepsilon_{\text{algo}} + \varepsilon_{\text{synth}} + \varepsilon_{\text{logical}} + \varepsilon_{\text{magic}}$) minimizing physical qubits or total wall-clock runtime subject to cryostat heat-load and decoder real-time backlog limits.
* **Hard Honesty Invariants:**
  * Fails closed with `INFEASIBLE_ABOVE_THRESHOLD` or `CRYOSTAT_THERMAL_LIMIT_EXCEEDED` when physical hardware cannot sustain the target logical error rate; never silently relaxes target $\varepsilon_{\text{total}}$.
* **Quantitative Acceptance Oracles:**
  * Produces Pareto frontier of `(physical_qubits, wall_clock_hours, cryostat_watts)` across physical error rates $p \in \{10^{-4}, 5\cdot 10^{-4}, 10^{-3}\}$ for compiled chemistry and factoring workloads, wired directly into `PhysicsBuildSuccessReport`.