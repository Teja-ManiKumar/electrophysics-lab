# Track 8 Spec — Physical Quantum Hardware, Open-System Dynamics & Control Electronics (`V3-066` – `V3-074`)

**Wave:** Wave 3 | **Primary Crate:** `crates/ep-kernel/ep-quantum/src/`
**Reference Benchmark Domain:** Open-system quantum dynamics, superconducting QPU layout & EM quantization, optimal pulse control, cryogenic RF control electronics, and QPU characterization.

---

## TODO V3-066 — General Multi-Modality Quantum Hamiltonian & Operator Algebra Engine

* **Target Folders/Files:** `crates/ep-kernel/ep-quantum/src/qobj.rs` *(new)*, `crates/ep-kernel/ep-quantum/src/qudit_coupler.rs`, `crates/ep-kernel/ep-quantum/src/devices.rs`.
* **Governing Quantum Linear Algebra & Modality Hamiltonians:**
  * Unified tensor-structure operator representation supporting `Dense`, `CSR`, and `Diagonal` storage over arbitrary composite Hilbert spaces $\mathcal{H} = \bigotimes_{k} \mathbb{C}^{d_k}$ (qubits, qutrits, qudits, truncated Fock resonators): Kronecker tensor products, partial trace $\operatorname{Tr}_B(\rho_{AB})$, partial transpose (negativity entanglement measure), Hermitian/unitary/trace checks, matrix exponential (Padé scaling-and-squaring), and sparse Lanczos/Arnoldi eigensolvers.
  * First-principles modality Hamiltonians (diagonalized in charge/flux/Fock basis, not textbook 2-level approximations):
    * **Superconducting Transmon / Fluxonium / SNAIL / Tunable Coupler:**
      $$\hat{H}_{\text{transmon}} = 4 E_C (\hat{n} - n_g)^2 - E_J \cos\hat{\varphi}, \quad \hat{H}_{\text{fluxonium}} = 4 E_C \hat{n}^2 + \frac{1}{2} E_L \hat{\varphi}^2 - E_J \cos(\hat{\varphi} - \varphi_{\text{ext}})$$
    * **Trapped-Ion Spin-Boson (Mølmer–Sørensen):** Coupled internal spin + quantized motional Fock modes.
    * **Neutral-Atom Rydberg Arrays:** $\hat{H} = \sum_i \frac{\Omega_i}{2}\hat{\sigma}_x^i - \Delta_i \hat{n}_i + \sum_{i<j} \frac{C_6}{|\mathbf{r}_i - \mathbf{r}_j|^6} \hat{n}_i \hat{n}_j$.
    * **Photonic Fock & Gaussian Modes** + **Semiconductor Spin-Qubit Exchange/Zeeman Hamiltonians**.
* **Hard Physical Invariants:**
  * Exact Hermiticity $\|H - H^\dagger\|_F < 10^{-13}$; partial trace preserves $\operatorname{Tr}(\rho_A) = 1$ and positive semidefiniteness ($\lambda_{\min}(\rho_A) \ge -10^{-13}$).
* **Quantitative Acceptance Oracles:**
  * Charge-basis transmon diagonalization ($N_c = 25$) reproduces Mathieu characteristic values ($f_{01}$, anharmonicity $\alpha = f_{12} - f_{01} \approx -E_C$, charge dispersion $\epsilon_m$) to `< 10^{-8}` relative accuracy; fluxonium sweet-spot ($\varphi_{\text{ext}} = \pi$) spectrum matches exact harmonic-oscillator-basis reference.

---

## TODO V3-067 — High-Order Adaptive Open-System Solvers, Steady-State & Correlation Spectra

* **Target Folders/Files:** `crates/ep-kernel/ep-quantum/src/lindblad.rs`, `crates/ep-kernel/ep-quantum/src/open_system.rs` *(new)*.
* **Governing Equations & Integrators:**
  * Time-dependent Schrödinger equation $i\hbar \dot{|\psi\rangle} = \hat{H}(t)|\psi\rangle$ and GKSL Lindblad master equation:
    $$\frac{d\rho}{dt} = -\frac{i}{\hbar}[\hat{H}(t), \rho] + \sum_k \gamma_k(t) \left(\hat{L}_k \rho \hat{L}_k^\dagger - \frac{1}{2}\{\hat{L}_k^\dagger \hat{L}_k, \rho\}\right)$$
  * **High-Order Adaptive Solvers:** Embedded Runge–Kutta **Tsit5 (5/4)**, **Vern7 (7/6)**, and **Vern9 (9/8)** with dense-output interpolation, plus **Krylov subspace Lanczos/Arnoldi** propagation $e^{-i H \Delta t}|\psi\rangle$ for large sparse Hamiltonians.
  * **Steady-State & Two-Time Correlations:** Sparse direct/iterative Liouvillian nullspace solver $\mathcal{L}\rho_{\text{ss}} = 0$ (with $\operatorname{Tr}\rho_{\text{ss}} = 1$ constraint) and quantum regression theorem two-time correlations $\langle \hat{A}(t+\tau)\hat{B}(t)\rangle$ -> emission/absorption spectra $S(\omega)$ via FFT.
* **Hard Physical Invariants:**
  * $|\operatorname{Tr}(\rho(t)) - 1| < 10^{-11}$, $\|\rho - \rho^\dagger\|_F < 10^{-11}$, and $\lambda_{\min}(\rho(t)) \ge -10^{-10}$ across all output times; steady state satisfies $\|\mathcal{L}\rho_{\text{ss}}\|_F < 10^{-10}$.
* **Quantitative Acceptance Oracles:**
  * Driven-damped Jaynes–Cummings cavity reproduces exact analytic vacuum Rabi splitting and Mollow triplet resonance fluorescence spectrum to `< 0.5%`.

---

## TODO V3-068 — Non-Markovian, Strong-Drive & Stochastic Quantum Bath Physics

* **Target Folders/Files:** `crates/ep-kernel/ep-quantum/src/non_markovian.rs` *(new)*, `crates/ep-kernel/ep-quantum/src/stochastic_me.rs` *(new)*.
* **Governing Open-System Bath Models:**
  * **Bloch–Redfield Master Equation:** Derive secular and non-secular Redfield tensor $R_{abcd}$ directly from arbitrary user-specified bath power spectral densities $S(\omega)$ (Ohmic, $1/f$ flux noise, Drude–Lorentz, Lorentzian TLS peaks) with optional secularization/positivity guard.
  * **Floquet–Markov Master Equation:** Compute Floquet modes/quasienergies for periodically driven strong-drive Hamiltonians $\hat{H}(t+T) = \hat{H}(t)$ and evaluate sideband bath transition rates.
  * **Hierarchical Equations of Motion (HEOM):** Exact non-Markovian bosonic (Matsubara/Padé exponential decomposition of bath correlation $C(t) = \sum_k c_k e^{-\nu_k t}$) and fermionic bath dynamics up to configurable hierarchy depth $N_K$.
  * **1/f Flux Noise & TLS Fluctuators + Stochastic Master Equations (SME):** Continuous homodyne/heterodyne dispersive measurement trajectories integrated with positivity-preserving **Rouchon** Kraus updates and strong-order-1.0 **Ito–Taylor** SDE solvers.
* **Hard Physical Invariants:**
  * Rouchon SME preserves $\operatorname{Tr}(\rho_c) = 1$ and $\rho_c \succeq 0$ identically on every stochastic shot; ensemble average of $N$ SME trajectories converges to unconditional Lindblad $\rho(t)$ at $O(1/\sqrt{N})$.
  * $1/f$ flux noise reproduces exact Gaussian Ramsey decay $\exp(-(t/T_\phi)^2)$ vs. Hahn echo extension.
* **Quantitative Acceptance Oracles:**
  * Spin-boson HEOM matches exact weak-coupling Bloch–Redfield limit and captures strong-coupling coherent-to-incoherent non-Markovian crossover; Floquet quasienergies match exact one-period propagator eigenvalues to `< 1e-10`.

---

## TODO V3-069 — Parametric Multi-Qubit QPU Chip Layout & 3D Full-Wave EM Quantization

* **Target Folders/Files:** `crates/ep-kernel/ep-quantum/src/qpu_design.rs`, `crates/ep-kernel/ep-em/src/eigenmode.rs`, `crates/ep-kernel/ep-chip/src/gdsii.rs`.
* **Governing Layout-to-Hamiltonian Physics:**
  * Parametric superconducting multi-qubit chip generator supporting **pocket transmon, crossmon, concentric transmon, fluxonium, tunable couplers, meander CPW readout resonators, Purcell filters, airbridges, flux bias lines, wirebond launchpads, flip-chip bump arrays**, and full GDSII + DRC export.
  * **3D EM Quantization (EPR & LOM):**
    * **Energy Participation Ratio (EPR):** Feed Track 3 3D Maxwell eigenmodes (`V3-027`) into Josephson junction elements ($L_J$) to extract participation matrix $p_{mj} = U_{mj} / U_m$, Kerr matrix $\chi_{mn} = -\frac{\hbar \omega_m \omega_n}{4 E_J} p_{mj} p_{nj}$ (anharmonicities $\alpha_m = \chi_{mm}/2$, dispersive shifts $\chi_{qr}$, parasitic ZZ crosstalk), and dielectric/conductor loss $T_1$.
    * **Lumped Oscillator Model (LOM):** Extract full multi-island electrostatic capacitance matrix $C$ -> invert to $C^{-1}$ -> build composite circuit Hamiltonian -> diagonalize dressed frequencies and couplings $g_{ij}$.
    * **Package Box-Mode Analysis:** Detect cavity modes of the metallic chip enclosure overlapping qubit/resonator bands.
* **Hard Physical Invariants:**
  * Participation sum rule $\sum_m p_{mj} = 1$ for every junction $j$ in complete mode basis; positive-definite capacitance matrix $C \succ 0$.
* **Quantitative Acceptance Oracles:**
  * Coupled transmon + $\lambda/4$ CPW resonator chip reproduces dressed dispersive shift $\chi$, coupling $g$, Purcell decay $\kappa_{\text{Purcell}} = (g/\Delta)^2 \kappa_r$, and substrate-loss $T_1$ within `< 5%` of reference 3D eigenmode quantization benchmarks.

---

## TODO V3-070 — Gradient-Based Optimal Quantum Pulse Control & Leakage Suppression

* **Target Folders/Files:** `crates/ep-kernel/ep-quantum/src/optimal_control.rs` *(new)*, `crates/ep-kernel/ep-quantum/src/openpulse.rs`, `crates/ep-kernel/ep-quantum/src/optimizer.rs`.
* **Governing Optimal Control Math:**
  * Time-sliced piecewise control Hamiltonian $\hat{H}(t_k) = \hat{H}_0 + \sum_m u_{m,k} \hat{H}_m$ over multi-level ($d \ge 3$) Hilbert spaces with analytical forward/backward propagator gradients (**GRAPE**) and chopped-random-basis (**CRAB**) parameterization optimized via L-BFGS-B.
  * Hardware-realistic transfer filter convolution (AWG finite rise time, cable distortion transfer function $h_{\text{line}}(t)$) differentiated via chain rule so optimized pulses remain valid *at the qubit* after line distortion.
  * Objective jointly maximizes subspace gate fidelity $F_{\text{gate}}$, minimizes non-computational leakage $L_1 = 1 - \operatorname{Tr}(P_C \mathcal{E}(P_C))/d_C$, and enforces robustness over detuning/amplitude uncertainty ensembles ($\pm \delta \Omega, \pm \delta \Delta$).
* **Hard Physical Invariants:**
  * Analytical GRAPE gradient matches central finite differences `< 1e-7`; synthesized pulse amplitudes strictly obey peak AWG clip bounds $|u_{m,k}| \le u_{\max}$.
* **Quantitative Acceptance Oracles:**
  * Synthesizes a 3-level transmon $X_{\pi/2}$ pulse achieving `> 99.95%` subspace fidelity with `< 1e-4` leakage to `|2>`, and a 6-level coupled-transmon CZ/iSWAP gate achieving `> 99.9%` coherent fidelity with simultaneous ZZ suppression.

---

## TODO V3-071 — RF Control Electronics, Multiplexed Readout DSP & Feedback Latency Physics

* **Target Folders/Files:** `crates/ep-kernel/ep-quantum/src/rf_control_dsp.rs` *(new)*, `crates/ep-kernel/ep-quantum/src/cryo_stack.rs`.
* **Governing Signal-Chain & FPGA DSP Physics:**
  * **Transmit Chain:** Fixed-point AWG/DAC quantization (12–16 bit ENOB, INL/DNL), Nyquist image filtering, IQ mixer amplitude/phase imbalance + DC LO leakage + 3rd-order intermodulation ($IIP_3$) spurs, and cryogenic cable attenuation/dispersion.
  * **Receive & Multiplexed Readout DSP:** Dispersive resonator response -> parametric amplifier (JPA/TWPA) gain + quantum-limited added noise ($n_{\text{add}} \ge 1/2$) -> HEMT noise figure -> ADC quantization -> digital **Polyphase Filter Bank (PFB)** & DDC channelizer -> matched-filter IQ integration weights -> linear/quadratic/Bayesian state discriminator (`|0>`, `|1>`, `|2>`).
  * **Real-Time Feedback Pipeline:** Cycle-exact latency accounting (resonator ring-down + coax flight time + ADC/PFB/classifier/decoder FPGA cycles + DAC launch) directly computing idle decoherence $1 - e^{-t_{\text{fb}}/T_1}$ during mid-circuit measurement & active reset.
* **Hard Physical Invariants:**
  * Added amplifier noise obeys Caves quantum limit ($T_{N,\text{eff}} \ge \hbar\omega / (2 k_B)$ for phase-insensitive amplification); SNR scales monotonically with readout integration time until $T_1$ decay dominates.
* **Quantitative Acceptance Oracles:**
  * Simulates 8-tone frequency-multiplexed PFB readout separating adjacent resonator tones with `> 50 dB` channel isolation and accurately predicts optimal readout duration minimizing total assignment + $T_1$-decay error.

---

## TODO V3-072 — Full Hardware Characterization & Calibration Protocol Suite

* **Target Folders/Files:** `crates/ep-kernel/ep-quantum/src/calibration_ft.rs`, `crates/ep-kernel/ep-quantum/src/characterization.rs` *(new)*.
* **Governing Experimental Calibration Physics:**
  * Unified simulation & experimental-data fitting pipelines for:
    * **Single-qubit tune-up:** Resonator spectroscopy, qubit spectroscopy, Rabi amplitude/duration, Ramsey $T_2^*$/detuning, Hahn & CPMG dynamical decoupling $T_2$, $T_1$ exponential decay, DRAG-$\beta$ error amplification.
    * **Gate benchmarking:** Standard & interleaved single/2-qubit Clifford Randomized Benchmarking (RB), **parallel & 2-qubit Cross-Entropy Benchmarking (XEB)** extracting linear XEB fidelity, speckle purity $\sqrt{\text{Var}(D p)}$, and coherent vs. incoherent error separation.
    * **Tomography & Mitigation:** MLE positive-semidefinite quantum state tomography, process tomography, gauge-invariant Gate-Set Tomography (GST), and tensor-product / correlated readout confusion-matrix mitigation ($M^{-1} \mathbf{p}$ with non-negative simplex projection).
* **Hard Physical Invariants:**
  * Reconstructed density matrices strictly satisfy $\rho \succeq 0, \operatorname{Tr}(\rho) = 1$; mitigated probability distributions satisfy $\sum_x p_x = 1, p_x \ge 0$; RB/XEB error bounds carry bootstrap 95% confidence intervals.
* **Quantitative Acceptance Oracles:**
  * Recovers injected $T_1, T_2, \epsilon_{\text{gate}}$, coherent over-rotation angle, and 4-qubit readout confusion matrix within `< 5%` across finite-shot synthetic and real experimental shot logs.

---

## TODO V3-073 — Bottom-Up Physical Pulse-to-Circuit Noise Channel Extractor

* **Target Folders/Files:** `crates/ep-kernel/ep-quantum/src/full_stack_physics.rs`, `crates/ep-kernel/ep-quantum/src/ptm_extract.rs` *(new)*.
* **Governing Superoperator Math:**
  * Execute multi-level (`d >= 3`) noisy pulse simulation (`V3-067`/`V3-068`/`V3-071`) over a complete operator basis to build the exact Choi matrix $\Lambda$ and Pauli Transfer Matrix $R_{ij} = \frac{1}{d}\operatorname{Tr}(P_i \mathcal{E}(P_j))$.
  * Apply **Pauli twirling** (extracting exact diagonal Pauli error probabilities $p_I, p_X, p_Y, p_Z, \dots$), **leakage/seepage rates** ($L_1, L_2$ between computational and `|2>` subspaces), **heralded erasure rates**, and **coherent diamond-norm excess** $\|\mathcal{E} - \mathcal{E}_{\text{twirl}}\|_\diamond$.
  * Emit calibrated gate-noise models feeding directly into Track 9 circuit/QEC simulators (`V3-079`).
* **Hard Physical Invariants:**
  * Choi matrix $\Lambda \succeq 0$ (complete positivity) and $\operatorname{Tr}_{\text{out}}(\Lambda) = I_{\text{in}}$ (trace preservation) to `< 1e-10`; twirled Pauli probabilities strictly non-negative and sum to $1 - L_1$.
* **Quantitative Acceptance Oracles:**
  * Extracts exact analytical amplitude-damping + dephasing Pauli-twirl error rates ($p_X = p_Y = \gamma_1/4$, $p_Z = \gamma_1/4 + \gamma_\phi/2$) to `< 1e-6` and faithfully captures leakage-induced hook errors in QEC.

---

## TODO V3-074 — End-to-End Cryogenic QPU Electro-Thermal-EM Yield Signoff

* **Target Folders/Files:** `crates/ep-kernel/ep-quantum/src/qpu_yield.rs` *(new)*, `crates/ep-kernel/ep-quantum/src/calibration_ft.rs`, `crates/ep-kernel/ep-core/src/yield_report.rs`.
* **Governing Coupled QPU Yield Pipeline:**
  * Propagate physical Josephson junction fabrication spread ($\sigma(R_n)/R_n \approx 1\text{–}3\%$ -> frequency collisions $|f_i - f_j| < |\alpha|$), 3D EM coupling spread, dilution-fridge heat load (`V3-032`), thermal photons, and pulse-extracted error rates (`V3-073`) through Monte Carlo QPU trials into `PhysicsBuildSuccessReport` (`LabScope::Quantum`).
  * Quantify chip yield against frequency-collision avoidance, $T_1/T_2$ floor, two-qubit fidelity ceiling, QEC sub-threshold margin ($p_{\text{phys}} < p_{\text{th}}$), and cryostat cooling margin.
* **Hard Honesty Invariants:**
  * Remains `MODEL_PREDICTED_PRE_HARDWARE` until anchored by SHA-256-sealed held-out QPU bench data (`V3-092`); fails closed (`0%` logical survival) whenever physical error exceeds QEC threshold or MXC quenches.
* **Quantitative Acceptance Oracles:**
  * Increasing JJ resistance spread from 0.5% to 4% monotonically decreases predicted multi-qubit QPU frequency-collision yield with exact Wilson 95% CIs and per-qubit collision attribution in 3D QPU Studio.