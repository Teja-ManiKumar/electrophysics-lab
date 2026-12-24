# Track 2 Spec — Sovereign Verilog-A Compiler, Compact Semiconductor Physics, 2D TCAD & Stiff/RF SPICE (`V3-015` – `V3-024`)

**Wave:** Wave 2 | **Primary Crate:** `crates/ep-kernel/ep-circuit/src/`
**Reference Benchmark Domain:** Industrial parallel SPICE engines, CMC compact device standards, and 2D semiconductor TCAD benchmarks.

---

## TODO V3-015 — Sovereign Verilog-A Frontend & Analytical-Jacobian Compiler

* **Target Folders/Files:** `crates/ep-kernel/ep-circuit/src/va_compiler.rs` *(new)*, `crates/ep-kernel/ep-circuit/src/expr_device.rs`, `crates/ep-kernel/ep-circuit/src/netlist.rs`.
* **Governing Math & Language Semantics:**
  * Parse standard IEEE/Accellera Verilog-A compact model subset: `discipline`, `nature`, `module`, `inout`/`electrical` ports, internal nodes, `parameter real/integer` with `from [lo:hi]` bounds, `analog begin ... end`, branch contributions `I(a,b) <+ f(V)` and `V(a,b) <+ g(I)`, time operators `ddt(Q)` (charge/flux stamp) and `idt()`, `limexp()`, `white_noise()`, `flicker_noise()`, `$temperature`, `$vt`, `analysis("dc"|"ac"|"tran"|"noise")`.
  * Compile analog blocks into an SSA intermediate graph separating resistive current vector $F(\mathbf{x})$ and charge/flux vector $Q(\mathbf{x})$:
    $$\mathbf{I}_{\text{dev}}(t) = F(\mathbf{x}(t)) + \frac{d}{dt} Q(\mathbf{x}(t))$$
  * Compute exact analytical sparse Jacobians $G = \partial F / \partial \mathbf{x}$ and $C = \partial Q / \partial \mathbf{x}$ via forward/reverse-mode automatic differentiation on the compiled SSA tape.
* **Major & Minor Numerical Details:**
  * `limexp(x)` smoothly linearizes $e^x$ above $x_{\max} = 80$ with $C^1$ continuity to prevent `f64::INFINITY` overflow during Newton iterations.
  * Smooth branch conditionals and `min`/`max` derivatives tracked accurately; zero-derivative singularities guarded.
* **Hard Physical Invariants:**
  * KCL conservation: sum of all branch contributions leaving any Verilog-A device equals zero ($\sum_p I_p \equiv 0$, $\sum_p Q_p \equiv 0$).
  * AD Jacobian matches central finite differences within `< 1e-8` relative error on all smooth operating points.
* **Fail-Closed Negative Controls:**
  * Undeclared nodes, out-of-range parameters, unsupported constructs, or non-finite contributions refused at compile/eval time with line/column diagnostics.
* **Quantitative Acceptance Oracles:**
  * Compile and run custom Verilog-A resistor, Shockley diode with depletion+diffusion charge `ddt(Q)`, nonlinear tunnel diode, and compact EKV MOSFET inside `ep-circuit` DC/AC/TRAN/NOISE and match analytic + external SPICE oracle `< 0.1%`.
* **Arbitrary-Input UI/CLI/IPC Wiring:**
  * Users can author and load arbitrary `.va` models directly in Component Invention Studio, SPICE netlists (`.hdl` / inline), and `ep-kernel-cli`.

---

## TODO V3-016 — Full Analytical Bulk-Planar MOSFET Compact Model (BSIM4-Class)

* **Target Folders/Files:** `crates/ep-kernel/ep-circuit/src/bsim4.rs` *(new)*, `crates/ep-kernel/ep-circuit/src/bsim.rs`, `crates/ep-kernel/ep-circuit/src/bsim_tables.rs`.
* **Governing Physics Equations:**
  * Replace 2D lookup-table interpolation as the primary evaluator with full analytical short-channel bulk MOSFET equations parameterized directly by standard BSIM4 model cards:
    * Effective threshold voltage $V_{th}(L_{\text{eff}}, W_{\text{eff}}, V_{bs}, V_{ds}, T)$ including body effect ($K_1, K_2$), short-channel charge sharing ($D_{vt0}, D_{vt1}, D_{vt2}$), narrow-width effect, reverse short-channel halo, and DIBL ($\eta_0, \eta_b, D_{\text{sub}}$).
    * Unified smooth inversion charge density $V_{gsteff}$ bridging subthreshold exponential ($n k_B T / q$) and strong inversion with $C^\infty$ continuity.
    * Effective mobility $\mu_{\text{eff}}(E_{\text{eff}}, T)$ with vertical-field degradation ($U_a, U_b, U_c$) and velocity saturation ($v_{\text{sat}}, A_{\text{bulk}}$), channel-length modulation ($P_{\text{clm}}$), DIBL output conductance ($P_{\text{dibl}}$), substrate current body effect (SCBE), gate-induced drain leakage (GIDL), and gate tunneling current ($I_{gs}, I_{gd}$).
    * **Ward–Dutton charge-conserving terminal charges** ($Q_g, Q_d, Q_s, Q_b$ with $Q_g + Q_d + Q_s + Q_b \equiv 0$) plus overlap/fringing and bias-dependent junction capacitances.
    * Thermal channel noise (holistic/SPICE2 + induced gate noise) and $1/f$ flicker noise (unified number/mobility fluctuation model).
* **Major & Minor Numerical Details:**
  * Exact drain-source symmetry around $V_{ds} = 0$ ($g_m, g_{ds}, C_{ij}$ smooth across $V_{ds} = 0$ so passive mixers and pass-transistor logic never exhibit Newton chattering).
  * Full temperature scaling ($T_{\text{nom}} \to T$) for $V_{th}(T), \mu(T), v_{\text{sat}}(T), R_{ds}(T), E_g(T)$.
  * Support geometry binning (`LMIN/LMAX/WMIN/WMAX`), multiplicity `M`, finger count `NF`, and stress/WPE parameters (`SA`, `SB`).
* **Hard Physical Invariants:**
  * Charge conservation $\sum_{k \in \{g,d,s,b\}} Q_k \equiv 0$, gauge invariance $\sum_j C_{ij} = 0$, passivity ($V_{ds} I_{ds} \ge 0$ at $V_{bs}=0$), and strict $C^1$ smoothness across subthreshold/linear/saturation and $V_{ds}=0$.
* **Fail-Closed Negative Controls:**
  * Negative oxide thickness $t_{ox} \le 0$, non-positive channel length/width, or temperature $T \le 0\text{ K}$ refused fail-closed.
* **Quantitative Acceptance Oracles:**
  * `< 1.0%` RMS error against external reference SPICE across SKY130A `nfet_01v8`/`pfet_01v8` and FreePDK45 across subthreshold (log-$I_d$), linear, saturation, $g_m/g_{ds}$, $C_{gg}(V_{gs})$, ring-oscillator frequency, and thermal/flicker noise PSD.

---

## TODO V3-017 — Multi-Gate FinFET/GAA & Surface-Potential MOSFET Models (BSIM-CMG & PSP-Class)

* **Target Folders/Files:** `crates/ep-kernel/ep-circuit/src/bsim_cmg.rs` *(new)*, `crates/ep-kernel/ep-circuit/src/psp.rs` *(new)*, `crates/ep-kernel/ep-circuit/src/bsim.rs`.
* **Governing Physics Equations:**
  * **Multi-Gate FinFET/GAA (BSIM-CMG class):** Implicit 1D Poisson-Boltzmann surface potential $\psi_s(V_g, V_{\text{ch}})$ solved via Halley's method (2–3 iterations to $10^{-14}\text{ V}$) for fin thickness $T_{\text{fin}}$, fin height $H_{\text{fin}}$, fin count `NFIN`, quantum mechanical confinement shift, ballistic/velocity-saturation transport, self-heating thermal node `T`, and charge-conserving terminal charges.
  * **Surface-Potential Bulk MOSFET (PSP class):** Exact analytical surface potential $\psi_s$ at source and drain, symmetric drift-diffusion channel current, and symmetric Ward–Dutton charges.
* **Hard Physical Invariants:**
  * Exact drain-source symmetry ($I_d(-V_{ds}) = -I_d(V_{ds})$) and $C^2$ smoothness through $V_{ds} = 0$ (verified via harmonic distortion / Gummel symmetry test).
* **Fail-Closed Negative Controls:**
  * Unlocks ASAP7 7nm FinFET simulation (replacing the previous ASAP7 refusal); refuses unphysical fin geometry ($T_{\text{fin}} \le 0, N_{\text{fin}} = 0$).
* **Quantitative Acceptance Oracles:**
  * Passes Gummel symmetry test (smooth $d^3 I_d / dV_x^3$ at $V_x = 0$) and matches ASAP7 7nm inverter VTC, delay, and $I_{\text{on}}/I_{\text{off}}$ against reference FinFET characterization within `< 2%`.

---

## TODO V3-018 — Complete Analog, Power & Emerging Device Library

* **Target Folders/Files:** `crates/ep-kernel/ep-circuit/src/devices.rs`, `crates/ep-kernel/ep-circuit/src/bjt_vbic.rs` *(new)*, `crates/ep-kernel/ep-circuit/src/power_devices.rs` *(new)*, `crates/ep-kernel/ep-circuit/src/emerging.rs` *(new)*.
* **Governing Physics Equations:**
  * **Bipolar (Gummel-Poon / VBIC):** Early effect, Kirk high-level injection, quasi-saturation, parasitic substrate PNP, excess phase, base-pushout transit time, thermal self-heating node.
  * **JFET / MESFET:** Quadratic/Curtice/Statz channel models with gate-junction diode clamping and depletion capacitance.
  * **Power VDMOS:** Nonlinear drain-gate $C_{rss}(V_{dg})$ (Miller plateau), nonlinear $C_{oss}(V_{ds})$, avalanche breakdown, integrated body diode with reverse-recovery charge $Q_{rr}$.
  * **Diodes:** Junction, Schottky, Zener/avalanche, PIN, varactor (hyperabrupt $C_j(V)$), and ESD snapback.
  * **Emerging:** Physical TEAM / Yakopcic memristor, ReRAM filamentary state ODE, and Landau-Khalatnikov ferroelectric capacitor ($E = 2\alpha P + 4\beta P^3 + 6\gamma P^5 + \rho dP/dt$).
* **Hard Physical Invariants:**
  * Passivity of all passive/2-terminal devices without power gain; exact charge conservation; smooth Jacobian limiting (`pnjlim`).
* **Quantitative Acceptance Oracles:**
  * Differential tests on BJT CE amplifier, VDMOS inductive buck switching (capturing Miller plateau & reverse recovery), Zener clamp, and ferroelectric hysteresis loop.

---

## TODO V3-019 — Complete SKY130A 29-Device-Family & GF180MCU Foundry Model Coverage

* **Target Folders/Files:** `data/reference-library/`, `crates/ep-kernel/ep-circuit/src/foundry_models.rs` *(new)*, `crates/ep-kernel/ep-circuit/src/spice_io.rs`.
* **Governing Scope:**
  * Populate SHA-256-sealed parameter packs and subcircuit instantiations for all **29 SKY130A device families** (`nfet_01v8`, `nfet_01v8_lvt`, `nfet_03v3_nvt`, `nfet_05v0_nvt`, `nfet_g5v0d10v5`, `nfet_g11v0d16v0`, `nfet_20v0*`, `pfet_01v8`, `pfet_01v8_lvt`, `pfet_01v8_hvt`, `pfet_g5v0d10v5`, `pfet_g5v0d16v0`, `pfet_20v0`, `esd_nfet`, `npn_05v0`, `pnp_05v0`, `diodes`, `cap_mim`, `cap_vpp`, `cap_var`, `res_generic`, `res_high`, `res_xhigh`, `special_sonosfet`, `special_sram`) plus GF180MCU 3.3V/5V/6V primitives.
  * Enforce device-specific four-terminal SOA envelopes ($V_{gs}, V_{ds}, V_{gd}, V_{gb}, V_{sb}, V_{db}$) per family (e.g., 1.95 V core vs. 5.5 V IO vs. 20 V HV).
* **Fail-Closed Negative Controls:**
  * Instantiating an unknown SKY130/GF180 model card or exceeding per-family SOA limits flags explicit refusal/violation telemetry.
* **Quantitative Acceptance Oracles:**
  * Automated characterization test sweeping all 29 SKY130A families + GF180MCU verifying valid DC operating point, finite small-signal parameters, and SOA boundary detection.

---

## TODO V3-020 — High-Scale Parallel Supernodal Sparse LU & Krylov-ILU Linear Solver

* **Target Folders/Files:** `crates/ep-kernel/ep-circuit/src/sparse.rs`, `crates/ep-kernel/ep-core/src/compute.rs`.
* **Governing Linear Algebra:**
  * Approximate Minimum Degree (AMD) & nested-dissection fill-reducing ordering for unsymmetric MNA matrices with saddle-point zeros.
  * **Symbolic-factorization reuse:** Separate symbolic elimination-tree/supernode analysis from numeric factorization so subsequent Newton steps and transient time steps reuse matrix structure with $O(\text{flops})$ numeric refactorization.
  * Static/threshold partial pivoting with BTF (Block Triangular Form) pre-ordering + iterative refinement (`dx += LU \ (b - A x)`) to achieve full `f64` machine precision.
  * Optional **GMRES / BiCGSTAB + ILUT(p, tol)** iterative solver for very large (>50,000 node) power-grid and RCX networks.
* **Hard Invariants:**
  * Scaled backward error $\|Ax - b\|_\infty / (\|A\|_\infty \|x\|_\infty + \|b\|_\infty) < 10^{-13}$ on nonsingular systems.
* **Fail-Closed Negative Controls:**
  * Zero pivot / structurally singular voltage-source loop or floating node returns exact singular row/node index (`SparseError::SingularNode`).
* **Quantitative Acceptance Oracles:**
  * Solve 100,000-node RC+diode power-grid/ladder benchmarks in native desktop mode within memory budget and `< 1e-12` KCL residual.

---

## TODO V3-021 — Industrial Stiff DC Homotopy & Continuation Solver

* **Target Folders/Files:** `crates/ep-kernel/ep-circuit/src/homotopy.rs`, `crates/ep-kernel/ep-circuit/src/solver.rs`.
* **Governing Continuation Math:**
  * Escalation ladder for stiff nonlinear DC convergence:
    1. Damped Newton with `pnjlim` / `fetlim` and trust-region line search.
    2. Dynamic `Gmin` stepping ($10^{-3} \to 10^{-12}\text{ S}$ across every nonlinear branch and node-to-ground).
    3. Adaptive Source Stepping ($\lambda: 0 \to 1$ with step halving on divergence).
    4. **Pseudo-Transient Continuation (PTC):** Add pseudo-capacitors $C_p \dot{v}$ and pseudo-inductors $L_p \dot{i}$ and integrate via Switched Evolution Relaxation (SER) $\Delta \tau_{k+1} = \Delta \tau_k \|F_k\| / \|F_{k+1}\|$ until $\|F(\mathbf{x})\|_\infty < \text{tol}$.
    5. **Predictor-Corrector Arc-Length Homotopy** tracking folds/turning points ($d\lambda/ds$ sign change) on snapback/Schmitt/latch-up circuits.
* **Hard Invariants:**
  * Final DC solution MUST be verified at $\lambda = 1, G_{\min} = G_{\min,\text{final}}$ (never returning an intermediate artificially shunted state).
* **Quantitative Acceptance Oracles:**
  * 100% convergence on adversarial suite: CMOS SRAM 6T latch, bandgap reference with startup, Schmitt trigger, BJT Wilson current mirror, ESD snapback, and high-gain op-amp in unity feedback.

---

## TODO V3-022 — Adaptive High-Order Stiff DAE Transient Integrator (BDF-1..5 & TR-BDF2)

* **Target Folders/Files:** `crates/ep-kernel/ep-circuit/src/transient.rs`.
* **Governing Integration Math:**
  * Variable-step, variable-order **BDF-1 through BDF-5** (Nordsieck history representation) + **TR-BDF2** (L-stable, zero ringing on switched inductors/capacitors) for charge/flux-form MNA DAEs:
    $$F(\mathbf{x}(t)) + \frac{d}{dt} Q(\mathbf{x}(t)) = \mathbf{b}(t)$$
  * Local Truncation Error (LTE) step-size controller using predictor-corrector difference:
    $$h_{\text{new}} = 0.85 \, h \left(\frac{\text{tol}}{\|\text{LTE}\|_{\text{WRMS}}}\right)^{1/(p+1)}$$
  * **Exact breakpoint queue** for PWL/PULSE source corners and **secant/Brent zero-crossing root finder** for switching events, clamping `BDF` back to order 1 across discontinuities to eliminate trapezoidal ringing.
* **Hard Physical Invariants:**
  * Global charge/energy conservation monitored per step; no unphysical ringing on ideal switch/inductor commutation.
* **Quantitative Acceptance Oracles:**
  * Measured $O(h^2)$–$O(h^5)$ convergence on stiff Van der Pol ($\mu = 1000$), resonant LC tank energy drift $< 10^{-5}$ over 100 cycles, and stiff buck-converter switching agreement `< 0.5%` vs. reference SPICE.

---

## TODO V3-023 — Multi-Tone Harmonic Balance, Shooting-Newton PSS & Periodic Noise RF Engine

* **Target Folders/Files:** `crates/ep-kernel/ep-circuit/src/harmonic_balance.rs`, `crates/ep-kernel/ep-circuit/src/rf_pss.rs` *(new)*.
* **Governing RF Math:**
  * **Multi-Tone HB:** Represent waveforms on multidimensional frequency grid $\omega_{\mathbf{k}} = \mathbf{k} \cdot \boldsymbol{\omega}_0$ (diamond/box truncation) with multidimensional DFT/IDFT, exact block-Toeplitz frequency-domain Jacobian $J_{\text{HB}} = \mathcal{F} \frac{\partial F}{\partial x} \mathcal{F}^{-1} + j\Omega \mathcal{F} \frac{\partial Q}{\partial x} \mathcal{F}^{-1}$, and GMRES matrix-free solve for large RF circuits.
  * **Autonomous Oscillators:** Add unknown oscillation frequency $f_0$ + phase-pinning equation $\text{Im}(V_{\text{probe}}[1]) = 0$.
  * **Shooting-Newton PSS:** Solve boundary value problem $\mathbf{x}(T) - \mathbf{x}(0) = 0$ via monodromy matrix $\Phi(T,0) = \partial \mathbf{x}(T) / \partial \mathbf{x}(0)$ for strongly nonlinear switching RF/SMPS circuits.
  * **Periodic Small-Signal (PAC / PXF / PNOISE):** Linearize around the periodic orbit to compute conversion gain, sideband folding, and cyclostationary oscillator phase noise $\mathcal{L}(\Delta f)$ in $\text{dBc/Hz}$.
* **Quantitative Acceptance Oracles:**
  * Two-tone diode/MOSFET mixer conversion gain & IIP3 within `< 0.5 dB`, Colpitts/ring oscillator $f_0$ within `< 0.5%`, and phase noise slope matching Leeson's $-20\text{ dB/dec}$ ($1/\Delta f^2$) and $-30\text{ dB/dec}$ ($1/\Delta f^3$) regimes.

---

## TODO V3-024 — 2D Semiconductor Drift-Diffusion TCAD PDE Solver & Adjoint Sensitivity

* **Target Folders/Files:** `crates/ep-kernel/ep-circuit/src/tcad_2d.rs` *(new)*, `crates/ep-kernel/ep-circuit/src/sensitivity.rs` *(new)*.
* **Governing Semiconductor PDEs:**
  * Coupled 2D steady-state & transient drift-diffusion system on non-uniform rectangular/triangular mesh:
    $$\nabla \cdot (\varepsilon \nabla \psi) = -q (p - n + N_D^+ - N_A^-)$$
    $$\frac{\partial n}{\partial t} = \frac{1}{q} \nabla \cdot \mathbf{J}_n - R_{\text{SRH}} - R_{\text{Auger}} + G_{\text{II}}, \quad \frac{\partial p}{\partial t} = -\frac{1}{q} \nabla \cdot \mathbf{J}_p - R_{\text{SRH}} - R_{\text{Auger}} + G_{\text{II}}$$
  * **Scharfetter–Gummel exponential discretization** along every mesh edge $e_{ij}$ using Bernoulli function $B(x) = x / (e^x - 1)$ (exact Taylor expansion near $|x| < 10^{-4}$ for numerical stability) to eliminate spurious carrier oscillations at high electric fields.
  * Coupled full-Newton (Gummel-bootstrapped) solve extracting terminal $I$–$V$, $C$–$V$, breakdown voltage, and 2D potential/carrier/electric-field maps.
  * **Adjoint Sensitivity:** Solve $J^T \boldsymbol{\lambda} = \nabla_{\mathbf{x}} \phi$ once per objective to get exact $\partial \phi / \partial \mathbf{p}$ for all $M$ design parameters in $O(1)$ linear solves.
* **Hard Physical Invariants:**
  * Carrier densities strictly positive ($n > 0, p > 0$), exact discrete flux conservation on every control volume, zero net current at thermal equilibrium ($V_{\text{bias}} = 0 \implies |I| < 10^{-18}\text{ A}$).
* **Quantitative Acceptance Oracles:**
  * 2D PN junction diode matches analytic depletion width $W_d$, built-in potential $V_{bi} = V_T \ln(N_A N_D / n_i^2)$, and ideal exponential slope $q / (k_B T)$ over 8 decades of current; 2D planar MOSFET reproduces threshold pinch-off and saturation.