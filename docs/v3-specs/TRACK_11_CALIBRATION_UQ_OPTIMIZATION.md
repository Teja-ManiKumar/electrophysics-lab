# Track 11 Spec — Real-World Calibration Pipelines, Lab Data Ingestion & Authentic UQ/Optimization (`V3-090` – `V3-096`)

**Wave:** Wave 4 | **Primary Crates:** `crates/ep-kernel/src/hardware_ingestion.rs`, `crates/ep-kernel/src/topology_coinventor.rs`, `crates/ep-kernel/ep-core/src/`, `formal/lean/`
**Reference Benchmark Domain:** Metrology/instrument data ingestion, Bayesian model calibration with held-out validation, global sensitivity/UQ, authentic yield optimization, and formal verification.

---

## TODO V3-090 — Universal Lab-Measurement & Open Instrument Data Importers

* **Target Folders/Files:** `crates/ep-kernel/src/hardware_ingestion.rs`, `crates/ep-kernel/src/bench_protocol.rs`, `crates/ep-kernel/src/lab_importers.rs` *(new)*.
* **Governing Open Measurement Formats:**
  * Fail-closed parsers carrying explicit measurement metadata (`instrument_id`, `calibration_date`, `temperature_k`, `uncertainty_1sigma`, `sha256`):
    1. **IEEE Touchstone 1.1/2.0** (`.s1p`, `.s2p`, `.s4p`, `.sNp` in `DB`, `MA`, `RI` formats; `Hz/kHz/MHz/GHz`; reference impedance $Z_0$).
    2. **Wafer PCM `.mdm` & IV/CV CSV** (exact device geometry $W, L$, die coordinates, bias sweeps, compliance-current flags).
    3. **Oscilloscope & Logic-Analyzer Captures** (CSV/binary time-series waveforms + open compressed `.sr` capture archives).
    4. **SCPI Live-Instrument Stream Protocol** (standard IEEE 488.2 SCPI command/response trace capture & replay without vendor-specific drivers).
    5. **QPU Experimental Shot & Calibration Logs** (`.b8`/JSON bitstring shot arrays, IQ cloud pairs, XEB circuit/outcome logs, $T_1$/$T_2$ decay traces).
* **Hard Invariants:**
  * Every imported dataset requires valid physical units, finite values, and explicit SHA-256 digest before entering calibration.
* **Fail-Closed Negative Controls:**
  * Truncated files, non-monotonic frequency grids, NaN readings, or missing reference impedance $Z_0$ refused with line-level diagnostics.
* **Quantitative Acceptance Oracles:**
  * Round-trip and malformed-input tests covering all 5 measurement formats, including real SKY130 `.mdm` specimens already archived under `benchmarks/evidence/phase23/raw/`.

---

## TODO V3-091 — Bayesian & Constrained Nonlinear Parameter Identification Engine

* **Target Folders/Files:** `crates/ep-kernel/src/calibration_fit.rs` *(new)*, `crates/ep-kernel/src/hardware_ingestion.rs`.
* **Governing Statistical Calibration Math:**
  * Strict **calibration / holdout partition enforcement** (reject any overlap between calibration and holdout record IDs fail-closed to eliminate data leakage).
  * **MAP Estimation:** Constrained **Levenberg–Marquardt / Trust-Region Reflective** solver minimizing weighted negative log-posterior:
    $$\mathcal{J}(\boldsymbol{\theta}) = \frac{1}{2}\sum_{i \in \text{cal}} \left(\frac{y_i - f(\mathbf{x}_i; \boldsymbol{\theta})}{\sigma_i}\right)^2 + \frac{1}{2}(\boldsymbol{\theta} - \boldsymbol{\theta}_0)^T \Sigma_0^{-1} (\boldsymbol{\theta} - \boldsymbol{\theta}_0)$$
  * **Posterior Parameter Uncertainty:** Compute Laplace covariance $\Sigma_{\text{post}} = (J^T W J + \Sigma_0^{-1})^{-1}$ and seeded **Metropolis–Hastings / Hamiltonian MCMC** posterior draws, propagating parameter uncertainty into **95% predictive intervals** on the held-out set.
  * **Identifiability & Overfitting Guards:** Check Fisher Information Matrix condition number / singular values (flag unidentifiable parameters explicitly) and refuse promotion to `HARDWARE_CALIBRATED` if held-out RMSE exceeds threshold or empirical 95% coverage falls outside calibrated bounds.
* **Hard Honesty Invariants:**
  * Calibration split NEVER touches holdout records during optimization; `ValidationTier::HardwareCalibrated` is granted *only* after passing both SHA-256 provenance and holdout residual checks.
* **Quantitative Acceptance Oracles:**
  * Recovers known physical parameters ($V_{th0}, \mu_0, R_{\text{th}}, T_1, \varepsilon_r$) from noisy synthetic + archived `.mdm` measurements with verified posterior coverage (`90%–98%` empirical coverage on held-out points) and refuses overfit/collinear models fail-closed.

---

## TODO V3-092 — Public Real-Hardware Calibration Benchmark Suite & Honest Residual Scorecards

* **Target Folders/Files:** `benchmarks/calibration/` *(new)*, `crates/ep-kernel/tests/v3_public_calibration.rs` *(new)*, `docs/VERIFICATION_STATUS.md`.
* **Governing Real-Measurement Anchoring:**
  * Pin publicly archived, openly licensed real physical measurement datasets under SHA-256 `MANIFEST.json`:
    1. Open 130 nm wafer IV/CV `.mdm` specimens (`benchmarks/evidence/phase23/raw/specimen-6208-*.mdm` and expanded open wafer PCM curves).
    2. Published open VNA microstrip/resonator Touchstone `.s2p` measurements.
    3. Publicly published superconducting QPU calibration & QEC shot datasets (XEB fidelity curves, readout confusion matrices, surface-code memory shots).
  * Run the Track 11 calibration engine (`V3-091`) on every dataset in CI and emit an **Honest Predicted-vs-Measured Scorecard** reporting exact calibration RMSE, held-out RMSE, max residual, systematic bias, and explicit regimes where the physics model still diverges.
* **Hard Honesty Invariants:**
  * Never cherry-pick away failing holdout points; never extrapolate a benchmark's `HARDWARE_CALIBRATED` status onto an unmeasured user-invented design (user designs remain `MODEL_PREDICTED_PRE_HARDWARE` unless their own hardware data is ingested).
* **Quantitative Acceptance Oracles:**
  * Reproducible CI scorecard generation with SHA-256 verified datasets and documented predicted-vs-measured error bars across silicon, RF/EM, and quantum domains.

---

## TODO V3-093 — Global Uncertainty Quantification & Sobol Variance Sensitivity Engine

* **Target Folders/Files:** `crates/ep-kernel/ep-core/src/uq_sobol.rs` *(new)*, `crates/ep-kernel/ep-circuit/src/monte_carlo.rs`.
* **Governing Global Sensitivity & UQ Math:**
  * **Quasi-Monte Carlo Sobol Sequences** (Joe–Kuo direction numbers, Owen scrambling) + **Latin Hypercube Sampling** achieving $O((\log N)^d / N)$ convergence vs. $O(1/\sqrt{N})$ crude MC.
  * **Saltelli Variance-Based Sobol Sensitivity Indices:** Compute exact first-order $S_i = \frac{\text{Var}_{X_i}(E[Y|X_i])}{\text{Var}(Y)}$ and total-effect $S_{Ti} = 1 - \frac{\text{Var}_{X_{\sim i}}(E[Y|X_{\sim i}])}{\text{Var}(Y)}$ indices attributing output variance and build-failure probability directly to each physical tolerance (e.g., 62% from $V_{th}$ mismatch, 28% from trace width, 10% from ambient $T$).
  * **Non-Intrusive Polynomial Chaos Expansion (PCE):** Hermite/Legendre orthogonal polynomial expansion via Smolyak sparse-grid quadrature for fast analytic mean, variance, and Sobol indices on smooth multiphysics models.
* **Hard Mathematical Invariants:**
  * $0 \le S_i \le S_{Ti} \le 1$ (within finite-sample CI), $\sum_i S_i \le 1 \le \sum_i S_{Ti}$; exact Ishigami function analytic Sobol indices matched to `< 1e-2`.
* **Quantitative Acceptance Oracles:**
  * Attributes failure variance across an analog bandgap, PCB differential channel, and transmon frequency spread accurately, surfacing top failure-driving tolerances in `BuildConfidencePanel.tsx`.

---

## TODO V3-094 — Authentic Physics-Driven Multi-Objective Yield & Tolerance-Centering Optimizer

* **Target Folders/Files:** `crates/ep-kernel/src/topology_coinventor.rs`, `crates/ep-kernel/ep-quantum/src/optimizer.rs`, `apps/electrophysics-3d/src/ui/cad/CoInventorStudio.tsx`.
* **Governing Authentic Optimization Math:**
  * Remove all synthetic/formula-only yield proxies from Co-Inventor; every candidate design MUST be evaluated by live physics solvers (`ep-circuit`, `ep-em`, `ep-logic`, `ep-chip`, `ep-pcb`, `ep-quantum`) under real PVT/tolerance corners.
  * Multi-objective Pareto optimization (**NSGA-II** + **Gaussian-Process Bayesian Optimization with Expected Hypervolume Improvement** + local **Nelder–Mead / SPSA** refinement) optimizing `(yield_lower_95_ci, power, area, delay/fidelity)` subject to hard SOA/DRC/thermal feasibility constraints.
* **Hard Honesty Invariants:**
  * Every Pareto-front candidate returned to the user is independently re-verified by the full exact solver (never trusting a surrogate prediction without exact physics confirmation) and carries its exact `ValidationTier`.
* **Quantitative Acceptance Oracles:**
  * Automatically centers transistor widths on a SKY130 comparator/amplifier and decoupling caps on a PCB PDN to raise verified Monte Carlo survival rate (Wilson lower 95% bound) from `< 75%` to `> 98%` with zero synthetic shortcuts.

---

## TODO V3-095 — Expanded Machine-Checked Formal Proofs

* **Target Folders/Files:** `formal/lean/EpFormal/`, `formal/lean/EpFormal.lean`, `formal/lean/VerifyAxioms.lean`, `.github/workflows/track7-lean4-formal-proofs.yml`.
* **Governing Formal Verification Theorems:**
  * Expand the machine-checked Lean 4 proof library (zero `sorry`, zero custom axioms verified by `VerifyAxioms.lean`) with formal proofs of:
    1. MNA Kirchhoff current-conservation & Ward–Dutton charge-conservation identity ($\sum Q_k = 0 \implies \sum_j C_{ij} = 0$).
    2. Tiered `ExecutionProfile` admission monotonicity and overflow-free memory-bound soundness (`V3-002`).
    3. Multi-radix noise-margin positivity soundness ($NM_k > 0 \implies$ non-overlapping symbol intervals).
    4. Pantelides/BLT structural rank conservation under alias elimination.
    5. Wilson 95% confidence-interval bounds ($0 \le p_- \le \hat{p} \le p_+ \le 1$ for all $0 \le k \le n, n \ge 1$).
* **Hard Invariants:**
  * Zero `sorry`, zero `axiom` escapes; `lake build` + `VerifyAxioms.lean` passes cleanly on CI.
* **Quantitative Acceptance Oracles:**
  * Total machine-checked theorems expanded from 23 to `>= 35` with 100% clean axiom audit.

---

## TODO V3-096 — End-to-End Real-Scale Reference Invention Regression Gallery

* **Target Folders/Files:** `benchmarks/v3_gallery/` *(new)*, `crates/ep-kernel/tests/v3_reference_gallery.rs` *(new)*, `docs/TUTORIALS_INVENT_TO_EXPORT.md` *(new)*.
* **Governing End-to-End Proof of Platform:**
  * Author, seal, and continuously test **10 complete, non-trivial, real-scale reference inventions** spanning the entire stack (`invent -> simulate -> stress -> export`):
    1. SKY130A 16-bit Hierarchical ALU (RTL -> P&R -> DRC=0 -> LVS -> RCX -> STA -> 2,400-trial MC -> GDSII).
    2. SKY130A Bandgap Reference + LDO Regulator (BSIM4/BJT stiff DC homotopy + AC PSRR + transient + mismatch MC).
    3. RV32IMAC + MMU + UART/SPI SoC booting real compiled ELF firmware with lockstep RVFI + thermal DVFS.
    4. Synchronous Buck Converter 4-Layer PCB with Closed-Loop MCU PID Firmware (PWM -> power MOSFET -> thermal -> ADC -> ISR -> Gerber X2/STEP).
    5. 8-Layer High-Speed Differential Bus PCB (SI eye/BER + PDN decap optimization + full DFM).
    6. 2.4 GHz RF Low-Noise Amplifier / Mixer (multi-tone HB IIP3 + 3D EM microstrip matching network).
    7. 2D TCAD Custom Junction / MOSFET Structure -> Compact Model Extraction -> Circuit Simulation.
    8. Multi-Qubit Superconducting Transmon QPU (GDSII -> 3D Maxwell EPR/LOM -> GRAPE CZ pulse -> PTM noise -> $d=17$ Sparse Blossom QEC + cryostat yield).
    9. Compiled Fault-Tolerant Quantum Chemistry Workload ($\text{H}_2$/$\text{LiH}$ JW/THC -> compiled subroutine graph -> joint physical-logical cryostat optimization).
    10. Acausal Electro-Thermal-Mechanical Actuator with FMI 2.0/3.0 Coupled Co-Simulation.
* **Quantitative Acceptance Oracles:**
  * All 10 reference inventions execute cleanly from real user-format inputs (0 preset shortcuts) in CI with complete verification dossiers and step-by-step contributor/user tutorials.