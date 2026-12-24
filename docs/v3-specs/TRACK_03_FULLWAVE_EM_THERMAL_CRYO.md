# Track 3 Spec — 3D Full-Wave Electromagnetics, Thermal & Structural Multiphysics (`V3-025` – `V3-032`)

**Wave:** Wave 3 | **Primary Crates:** `crates/ep-kernel/ep-em/src/`, `crates/ep-kernel/ep-thermal/src/`, `crates/ep-kernel/ep-packager/src/`
**Reference Benchmark Domain:** Full-wave 3D Maxwell FEM/FDTD cavity & microstrip benchmarks, thermo-mechanical package FEM, cryogenic superconducting RF.

---

## TODO V3-025 — Unstructured 2D/3D Conforming Mesh Generator & Adaptive Refinement

* **Target Folders/Files:** `crates/ep-kernel/ep-em/src/mesh.rs` *(new)*, `crates/ep-kernel/ep-em/src/lib.rs`.
* **Governing Geometry & Algorithms:**
  * **2D Constrained Delaunay Triangulation (CDT):** Bowyer–Watson insertion + constraint-edge recovery + Ruppert quality refinement enforcing minimum angle $\theta_{\min} \ge 20^\circ$ and local size field $h(\mathbf{x})$ around trace corners/gaps.
  * **3D Tetrahedral Mesher:** Layered prism-to-tetrahedron extrusion for planar/multi-layer PCB/QPU/silicon geometries plus general 3D Bowyer–Watson / boundary-preserving tetrahedralization with exact multi-material region tagging.
  * **Adaptive h-Refinement:** Zienkiewicz–Zhu / residual-based element error estimator marking top $\theta\%$ elements (Dörfler marking) for newest-vertex bisection / longest-edge refinement.
* **Hard Geometric Invariants:**
  * Strict positive signed element volume/area ($\det J > 0$ on 100% of triangles/tetrahedra), watertight manifold boundary (every interior face shared by exactly 2 elements, zero hanging nodes after closure).
* **Fail-Closed Negative Controls:**
  * Self-intersecting input polygons, zero-thickness degenerate solids, or non-finite coordinates refused before meshing.
* **Quantitative Acceptance Oracles:**
  * Meshes a multi-layer CPW + transmon pocket + metallic enclosure box with zero inverted tetrahedra and verified element aspect ratio bounds.

---

## TODO V3-026 — 3D Frequency-Domain Curl-Curl Full-Wave Maxwell Vector FEM

* **Target Folders/Files:** `crates/ep-kernel/ep-em/src/fem_maxwell.rs` *(new)*, `crates/ep-kernel/ep-em/src/lib.rs`.
* **Governing PDE & Discretization:**
  * Time-harmonic vector Helmholtz / curl-curl equation:
    $$\nabla \times (\mu_r^{-1} \nabla \times \mathbf{E}) - k_0^2 \left(\varepsilon_r - j\frac{\sigma}{\omega\varepsilon_0}\right)\mathbf{E} = -j\omega\mu_0 \mathbf{J}_{\text{imp}}$$
  * **Mandatory Discretization:** First-order (and second-order optional) **Nedelec $H(\text{curl})$ curl-conforming tetrahedral edge basis functions** $\mathbf{N}_{ij} = \lambda_i \nabla \lambda_j - \lambda_j \nabla \lambda_i$ (tangential continuity across faces, normal discontinuity across dielectric jumps — eliminating spurious eigenmodes).
  * Boundary conditions: PEC ($\hat{\mathbf{n}} \times \mathbf{E} = 0$), PMC ($\hat{\mathbf{n}} \times \mathbf{H} = 0$), Leontovich surface impedance $Z_s = (1+j)\sqrt{\omega\mu / (2\sigma)}$ for finite-conductivity copper, uniaxial **PML** (Perfectly Matched Layer) absorbing boundaries, and coaxial/waveguide/lumped ports.
  * Complex sparse direct LU + shifted-Laplacian GMRES solver (`ep_core::compute`).
* **Hard Physical Invariants:**
  * Discrete divergence-free property in source-free regions; Poynting energy conservation $\text{Re}(P_{\text{in}}) = \text{Re}(P_{\text{out}}) + P_{\text{loss}}$ within `< 1e-4`.
* **Quantitative Acceptance Oracles:**
  * Rectangular waveguide $\text{TE}_{10}$ cutoff frequency $f_c = c/(2a)$ and propagation constant $\beta(\omega) = \sqrt{k_0^2 - (\pi/a)^2}$ within `< 0.5%` across $1.2 f_c \dots 1.9 f_c$; loaded cavity input impedance matches analytic formula `< 1%`.

---

## TODO V3-027 — 3D Electromagnetic Eigenmode Solver

* **Target Folders/Files:** `crates/ep-kernel/ep-em/src/eigenmode.rs` *(new)*, `crates/ep-kernel/ep-em/src/fem_maxwell.rs`.
* **Governing Eigenproblem:**
  * Generalized sparse Hermitian / complex-symmetric eigenproblem assembled from Nedelec stiffness $S$ and mass $T$:
    $$S \mathbf{e} = k_0^2 T \mathbf{e}, \quad S_{mn} = \int_\Omega \mu_r^{-1} (\nabla \times \mathbf{N}_m) \cdot (\nabla \times \mathbf{N}_n)\, dV, \quad T_{mn} = \int_\Omega \varepsilon_r \mathbf{N}_m \cdot \mathbf{N}_n\, dV$$
  * Solve for the $k$ lowest physical modes near target shift $\sigma = (2\pi f_{\text{target}}/c)^2$ using **Shift-Invert Implicitly Restarted Arnoldi / Lanczos**, explicitly projecting out the static gradient nullspace $\nabla \phi$ ($k_0 = 0$ modes).
  * Compute conductor + dielectric loss quality factor $Q_u = \omega U_{\text{stored}} / P_{\text{loss}}$ and per-element electric/magnetic energy participation fractions.
* **Hard Physical Invariants:**
  * Zero spurious (non-physical) modes in the computed spectrum; orthogonality $\mathbf{e}_i^H T \mathbf{e}_j = \delta_{ij}$ to `< 1e-10`.
* **Quantitative Acceptance Oracles:**
  * Rectangular PEC cavity ($a \times b \times d$) first 6 eigenmodes $f_{mnp} = \frac{c}{2}\sqrt{(m/a)^2 + (n/b)^2 + (p/d)^2}$ match exact analytic values to `< 0.5%`, including degenerate mode multiplicities; dielectric-loaded cavity matches transcendental characteristic equation `< 1%`.

---

## TODO V3-028 — Full-Wave Multi-Port S/Y/Z Extraction & Passivity-Enforced Circuit Macromodels

* **Target Folders/Files:** `crates/ep-kernel/ep-em/src/sparam_macromodel.rs` *(new)*, `crates/ep-kernel/ep-circuit/src/netlist.rs`.
* **Governing Math:**
  * Extract $N \times N$ multi-port scattering matrix $S(\omega)$ from 3D FEM port fields and export IEEE Touchstone 1.1/2.0 (`.sNp`).
  * **Rational Vector Fitting (Gustavsen–Semlyen):** Fit $Y(s) \approx D + sE + \sum_{k=1}^{P} \frac{R_k}{s - a_k}$ with stable poles $\text{Re}(a_k) < 0$.
  * **Passivity Enforcement:** Verify Hamiltonian matrix eigenvalues of the state-space realization $(A, B, C, D)$ have no pure-imaginary crossings; perturb $R_k$ via constrained quadratic programming if $\lambda_{\min}(Y(j\omega) + Y^H(j\omega)) < 0$ at any frequency.
  * Synthesize exact passive SPICE equivalent state-space / RLGC companion stamp directly into `ep-circuit`.
* **Hard Physical Invariants:**
  * **Passivity:** Singular values $\sigma_{\max}(S(j\omega)) \le 1 + 10^{-10}$ for all passive structures across all $\omega \in [0, \infty)$.
  * **Reciprocity:** $\|S - S^T\|_F < 10^{-6}$ for reciprocal media.
  * **Causality:** Kramers–Kronig consistency (no pre-cursor impulse response for $t < 0$).
* **Quantitative Acceptance Oracles:**
  * 2-port microstrip transmission line and 4-port coupled-line directional coupler S-parameters match analytic/reference curves `< 0.5 dB` and remain strictly stable in a 10,000-step transient MNA simulation.

---

## TODO V3-029 — 3D Transient FDTD Maxwell Solver & Broadband EMI/Radiation Engine

* **Target Folders/Files:** `crates/ep-kernel/ep-em/src/fdtd_3d.rs` *(new)*.
* **Governing Equations & Stability:**
  * Staggered 3D **Yee grid** leapfrog updates for $\mathbf{E}^{n+1/2}$ and $\mathbf{H}^{n+1}$ with strict Courant–Friedrichs–Lewy stability condition:
    $$\Delta t \le \frac{S_c}{c \sqrt{\Delta x^{-2} + \Delta y^{-2} + \Delta z^{-2}}}, \quad S_c \le 0.99$$
  * **Convolutional PML (CPML)** absorbing boundaries ($R < -60\text{ dB}$ reflection), auxiliary differential equation (ADE) dispersive Debye/Lorentz dielectrics, broadband Gaussian-pulse excitation + on-the-fly DFT for multi-frequency $S(f)$ in one run, and Huygens-box near-to-far-field (NTFF) radiation pattern + EMI shielding effectiveness.
* **Hard Physical Invariants:**
  * Zero late-time numerical instability (energy decays monotonically after excitation ceases in passive domains); discrete Gauss's law $\nabla_h \cdot (\varepsilon \mathbf{E}) = \rho$ conserved to machine precision.
* **Quantitative Acceptance Oracles:**
  * Half-wave dipole resonance ($f_0 \approx 0.48 c / L$) and radiation pattern ($E_\theta \propto \cos(\frac{\pi}{2}\cos\theta)/\sin\theta$) match analytic theory within `< 2%`; rectangular shielding box aperture leakage matches cavity resonance peaks.

---

## TODO V3-030 — 3D Coupled Electro-Thermal-Mechanical FEM

* **Target Folders/Files:** `crates/ep-kernel/ep-thermal/src/fem_3d.rs` *(new)*, `crates/ep-kernel/ep-thermal/src/pde.rs`, `crates/ep-kernel/ep-packager/src/thermomech.rs` *(new)*.
* **Governing Coupled PDEs:**
  * 3D anisotropic transient heat equation with temperature-dependent conductivity $\mathbf{K}(T)$ and nonlinear radiative boundary condition:
    $$\rho c_p \frac{\partial T}{\partial t} = \nabla \cdot (\mathbf{K}(T) \nabla T) + q_{\text{Joule}}(\mathbf{x}, T), \quad -\mathbf{n} \cdot \mathbf{K}\nabla T = h_{\text{conv}}(T - T_\infty) + \epsilon \sigma_{\text{SB}}(T^4 - T_\infty^4)$$
  * 3D linear thermo-elastic Navier-Cauchy structural mechanics:
    $$\nabla \cdot \boldsymbol{\sigma} = \mathbf{0}, \quad \boldsymbol{\sigma} = \mathbb{C} : \left(\boldsymbol{\varepsilon}(\mathbf{u}) - \boldsymbol{\alpha}_{\text{CTE}}(T - T_{\text{ref}})\mathbf{I}\right)$$
  * Compute von Mises equivalent stress $\sigma_{\text{vM}}$, die/PCB CTE warpage deflection $\Delta z$, and Coffin–Manson / Engelmaier solder-joint thermal-cycling fatigue life $N_f$.
* **Hard Physical Invariants:**
  * Steady-state total boundary heat outflow equals integrated internal Joule heat generation within `< 1e-6` relative error; rigid-body equilibrium $\int_{\partial \Omega} \mathbf{t}\, dA = \mathbf{0}$.
* **Quantitative Acceptance Oracles:**
  * 3D heated bar/plate matches analytic 1D/2D steady-state Fourier & Timoshenko bi-material strip curvature formula to `< 1%`.

---

## TODO V3-031 — Silicon & Interconnect Wear-Out Reliability Physics

* **Target Folders/Files:** `crates/ep-kernel/ep-thermal/src/aging.rs`, `crates/ep-kernel/ep-core/src/yield_report.rs`.
* **Governing Reliability Physics:**
  * **Electromigration (Black's Law + Blech Length):** $\text{MTTF}_{\text{EM}} = A J^{-n} \exp\!\left(\frac{E_a}{k_B T}\right)$ with Blech immortality cutoff $(J \cdot L) < (J L)_{\text{crit}}$.
  * **TDDB (Oxide Breakdown):** Field-driven Weibull failure rate $F(t) = 1 - \exp(-(t/\eta(E_{ox}, T))^\beta)$ scaled by total active gate area.
  * **NBTI / PBTI & HCI:** Mission-profile-integrated threshold shift $\Delta V_{th}(t) = A_{\text{BTI}} \exp(-\frac{E_a}{k_B T}) V_{ov}^\gamma t^n \cdot f_{\text{recovery}}(\text{duty})$ fed back into end-of-life STA timing and analog offset drift.
* **Hard Invariants:**
  * All wear-out degradations strictly monotone non-decreasing with temperature, voltage stress, current density, and mission lifetime; zero fabricated foundry parameters (uncalibrated process aging constants clearly marked `MODEL_PREDICTED_PRE_HARDWARE`).
* **Quantitative Acceptance Oracles:**
  * Verifies Blech immunity threshold, Arrhenius $T$-acceleration ratio, and end-of-life timing/yield degradation propagation into `PhysicsBuildSuccessReport`.

---

## TODO V3-032 — Multi-Stage Cryogenic Thermal, Coax Noise & Kinetic Inductance Engine

* **Target Folders/Files:** `crates/ep-kernel/ep-thermal/src/cryo.rs`, `crates/ep-kernel/ep-quantum/src/cryo_stack.rs`.
* **Governing Cryogenic & Superconducting Physics:**
  * Nonlinear multi-stage thermal balance across 300 K / 50 K / 4 K / 1 K (still) / 100 mK (cold plate) / 15 mK (mixing chamber) using temperature-integrated material thermal conductivity $\int_{T_1}^{T_2} \kappa(T)\, dT$ for stainless steel, CuNi, NbTi, and BeCu coax lines plus active heat dissipation from cryogenic HEMT amplifiers and attenuators.
  * Cascaded thermal photon occupation across attenuator chain:
    $$n_{\text{out}}(\omega) = \frac{n_{\text{in}}(\omega)}{A} + \left(1 - \frac{1}{A}\right) \frac{1}{\exp(\hbar\omega / k_B T_{\text{stage}}) - 1}$$
  * Mattis–Bardeen / London kinetic inductance per square $L_k = \frac{\hbar R_\square}{\pi \Delta_0 \tanh(\Delta_0 / 2 k_B T)}$ for Nb/Al/TiN superconducting resonators.
* **Hard Physical Invariants:**
  * Mixing-chamber quench triggered fail-closed whenever total 15 mK heat load exceeds stage cooling curve $\dot{Q}_{\text{cool}}(T_{\text{MXC}})$; photon number strictly positive and bounded by Bose-Einstein limits.
* **Quantitative Acceptance Oracles:**
  * Reproduces standard 60 dB cryogenic drive-line attenuation thermal photon floor ($n_{\text{th}} < 10^{-3}$ at 5 GHz, 15 mK) and Nb/Al kinetic inductance shift vs. film thickness within `< 2%`.