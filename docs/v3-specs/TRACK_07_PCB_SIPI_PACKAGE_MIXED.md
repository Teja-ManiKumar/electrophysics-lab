# Track 7 Spec — High-Speed PCB Layout, Signal/Power Integrity & Manufacturing DFM (`V3-058` – `V3-065`)

**Wave:** Wave 2 | **Primary Crates:** `crates/ep-kernel/ep-pcb/src/`, `crates/ep-kernel/ep-packager/src/`, `crates/ep-kernel/ep-mixed/src/`, `crates/ep-kernel/ep-avr/src/`
**Reference Benchmark Domain:** Multi-layer high-speed PCB layout, SI/PI transmission-line & PDN physics, IC package co-design, and mixed-signal power-electronics co-simulation.

---

## TODO V3-058 — High-Layer 2L–16L+ Stackup, Dispersive Dielectrics & Via-Span Modeling

* **Target Folders/Files:** `crates/ep-kernel/ep-pcb/src/stackup.rs`, `crates/ep-kernel/ep-pcb/src/parasitics.rs`, `crates/ep-kernel/ep-em/src/tline.rs`.
* **Governing Electromagnetic & Material Physics:**
  * Support symmetric/asymmetric 2-layer through 16+ layer stackups (`core`, `prepreg`, `copper`, `soldermask`) with explicit thickness, copper weight ($\text{oz/ft}^2 \to \mu\text{m}$), and etch-factor trapezoidal trace cross-sections.
  * **Causal Dispersive Dielectric Model (Djordjevic–Sarkar):**
    $$\varepsilon(\omega) = \varepsilon_\infty + \frac{\Delta \varepsilon}{\ln(\omega_2 / \omega_1)} \ln\!\left(\frac{\omega_2 + j\omega}{\omega_1 + j\omega}\right)$$
    ensuring exact Kramers–Kronig causality across DC–100 GHz.
  * **Conductor Skin-Effect & Surface Roughness (Hammerstad–Jensen & Huray Snowball):**
    $$R_{\text{ac}}(f) = R_{\text{dc}} + R_{\text{skin}}(f) \cdot K_{\text{rough}}(f, R_q, A_{\text{matte}})$$
  * **Via-Span & Stub Modeling:** Through-hole, blind, buried, and stacked/staggered microvias with antipad capacitance, barrel inductance, and resonant stub quarter-wave notch $f_{\text{stub}} = c / (4 L_{\text{stub}} \sqrt{\varepsilon_r})$ plus back-drill stub truncation.
* **Hard Physical Invariants:**
  * Stackup dielectric loss tangent $\tan\delta(\omega) \ge 0$ and $\text{Re}(\varepsilon(\omega)) \ge 1$ for all $\omega \ge 0$; causal impulse response ($h(t) = 0$ for $t < 0$).
  * Asymmetric stackup warpage warning emitted if copper/dielectric symmetry imbalance exceeds threshold.
* **Fail-Closed Negative Controls:**
  * Invalid blind/buried via span crossing non-adjacent sequential lamination cycles or drill diameter $\ge$ pad diameter refused fail-closed.
* **Quantitative Acceptance Oracles:**
  * Single-ended $50\,\Omega$ microstrip/stripline and $90\,\Omega$/$100\,\Omega$ differential-pair impedance synthesis matches Track 3 2D/3D EM solver within `< 1.5%`; via-stub resonance frequency matches analytic $\lambda/4$ within `< 2%`.
* **Arbitrary-Input UI/CLI/IPC Wiring:**
  * Full interactive stackup editor in PCB Studio + JSON/S-expression stackup schema in `ep-kernel-cli`.

---

## TODO V3-059 — Interactive Push-and-Shove, Diff-Pair Phase Tuning & Multi-Net Autorouter

* **Target Folders/Files:** `crates/ep-kernel/ep-pcb/src/pns_router.rs`, `crates/ep-kernel/ep-pcb/src/astar_router.rs`, `crates/ep-kernel/ep-pcb/src/router.rs`, `crates/ep-kernel/ep-pcb/src/polygon_pour.rs`.
* **Governing Geometry & Routing Algorithms:**
  * Exact `i64` nanometer R-tree spatial index over pads, tracks, vias, arcs, keepouts, and copper pours (`0` floating-point clearance drift).
  * **Push-and-Shove (PnS) Engine:** Interactive walkaround + obstacle shove solver propagating displacement springs along neighboring octilinear ($45^\circ$/$90^\circ$) tracks while respecting locked segments, net-class clearances, and via-keepout zones.
  * **Differential-Pair & Length/Phase Matching:** Coupled dual-trace routing maintaining constant gap $s_{\text{diff}}$ around corners, local intra-pair skew compensation bumps right at bends, and trombone/sawtooth meander tuning matching target delay/length within $\pm 50\,\mu\text{m}$ ($\approx 0.3\text{ ps}$).
  * **Teardrops, Via Stitching & Global Rip-Up-and-Reroute:** Automatic teardrop pad transitions, ground-plane stitching-via fences at $\le \lambda/10$, and PathFinder negotiated-congestion multi-net autorouting across all copper layers.
* **Hard Invariants:**
  * Every shove/meander/autoroute commit maintains zero DRC clearance violations and zero broken net connectivity.
* **Fail-Closed Negative Controls:**
  * Unroutable net or unsatisfiable length-match target inside available corridor returns explicit failure region rather than silently violating clearance.
* **Quantitative Acceptance Oracles:**
  * Routes a 4-layer MCU + DDR/SPI differential bus board with 100% completion, intra-pair skew `< 1 ps`, and `0` DRC errors.

---

## TODO V3-060 — Comprehensive PCB Constraint DRC & Manufacturing DFM Signoff Engine

* **Target Folders/Files:** `crates/ep-kernel/ep-pcb/src/drc_rules_engine.rs`, `crates/ep-kernel/ep-pcb/src/drc.rs`, `crates/ep-kernel/ep-pcb/src/schematic_erc.rs`.
* **Governing Electrical & Fabrication Rules:**
  * Net-class matrix clearances (track-to-track, pad-to-pad, hole-to-copper, board-edge pullback), **IPC-2221B** high-voltage external/internal creepage & clearance by peak working voltage and altitude/coating class.
  * **Fabrication DFM Rules:** Acute-angle acid traps ($< 90^\circ$ copper junctions), copper slivers below fab minimum width, minimum annular ring (pad radius minus drill radius), solder-mask dam/web minimum bridge width, silkscreen-over-exposed-pad clipping, unplated-slot clearances, and starved thermal reliefs.
  * **IPC-2152 Trace Ampacity & Fusing:** Cross-section thermal rise $\Delta T(I, A_{\text{cu}}, \text{layer})$ and Onderdonk fusing current limit wired into `PhysicsBuildSuccessReport`.
* **Hard Invariants:**
  * Every violation carries `(rule_id, severity, layer, exact_xy_mm, measured, limit, net_a, net_b)` for instant 2D/3D pinpointing.
* **Fail-Closed Negative Controls:**
  * Adversarial violation suite (one acute acid trap, one 0.05 mm sliver, one insufficient HV creepage, one missing annular ring, one silkscreen-on-pad) catches 100% of injected defects.
* **Quantitative Acceptance Oracles:**
  * Runs full DRC+DFM on a 5,000-segment 8-layer board in `< 200 ms` native with `0` false negatives on the adversarial defect suite.

---

## TODO V3-061 — Coupled Multi-Aggressor Signal Integrity, IBIS Buffers & Eye-Diagram/BER Engine

* **Target Folders/Files:** `crates/ep-kernel/ep-pcb/src/sipi.rs`, `crates/ep-kernel/ep-packager/src/ibis.rs`, `crates/ep-kernel/ep-circuit/src/ltra.rs`.
* **Governing Signal-Integrity Physics:**
  * Multi-conductor coupled transmission-line Telegrapher equations with frequency-dependent per-unit-length $R(f), L(f), G(f), C(f)$ matrices (modal decomposition / Track 3 vector-fitted S-parameters):
    $$\frac{\partial \mathbf{V}}{\partial z} = -(R + j\omega L)\mathbf{I}, \quad \frac{\partial \mathbf{I}}{\partial z} = -(G + j\omega C)\mathbf{V}$$
  * Full **IBIS** (`[Pullup]`, `[Pulldown]`, `[POWER Clamp]`, `[GND Clamp]`, `[Ramp]`, `[Rising/Falling Waveform]`, `C_comp`, package RLC) nonlinear driver/receiver stamping into transient MNA.
  * **Crosstalk, TDR & Statistical Eye / BER:** Compute coupled victim **NEXT** and **FEXT** across $K$ aggressors, simulated TDR impedance profile $Z(t)$, PRBS-7/15/31 transient eye diagram (eye height, eye width, jitter), and Peak Distortion Analysis / statistical **bathtub BER** curve down to $10^{-12}$.
* **Hard Physical Invariants:**
  * Passive channel insertion loss $|S_{21}(f)| \le 1$; TDR impedance converges to exact $Z_0$ on uniform lossless lines; eye height strictly degrades under impedance mismatch or increased aggressor coupling.
* **Quantitative Acceptance Oracles:**
  * Lossless coupled-microstrip NEXT/FEXT matches closed-form backward/forward coupling coefficient formulas ($K_b = \frac{1}{4}(C_m/C + L_m/L)$, $K_f = \frac{1}{2}(C_m/C - L_m/L)$) within `< 2%`; step TDR detects a $65\,\Omega$ discontinuity segment to `< 2 mm` spatial error.

---

## TODO V3-062 — Power Integrity & PDN Target-Impedance Optimization Engine

* **Target Folders/Files:** `crates/ep-kernel/ep-pcb/src/pdn_thermal.rs`, `crates/ep-kernel/ep-pcb/src/pours.rs`.
* **Governing Power-Integrity Physics:**
  * **DC IR-Drop & Current Density:** 2D finite-volume resistive plane mesh across all power/ground copper pours (including perforated antipad cutouts around via fields) coupled to vertical via-barrel resistances, solving for worst-case sink voltage drop, peak copper current density $J_{\max}$, and Joule plane heating.
  * **AC PDN Impedance $Z_{\text{PDN}}(f)$:** Cavity/PEEC plane-pair spreading inductance + VRM output impedance ($R_{\text{vrm}} + j\omega L_{\text{vrm}}$) in parallel with discrete MLCC/bulk decoupling capacitors modeled with exact `(C, ESR, ESL, mounting_via_inductance)` across $1\text{ kHz} \dots 2\text{ GHz}$:
    $$Z_{\text{target}} = \frac{V_{DD} \cdot \Delta_{\text{ripple}}}{I_{\text{transient}}}$$
  * **Automated Decap Optimization:** Select minimum-BOM capacitor mix & placement minimizing anti-resonance peaks above $Z_{\text{target}}(f)$.
* **Hard Physical Invariants:**
  * Exact KCL current balance across every power plane; parallel decap anti-resonance peak frequencies match exact $f_{\text{anti}} = \frac{1}{2\pi\sqrt{L_{\text{loop}} C_{\text{eff}}}}$.
* **Quantitative Acceptance Oracles:**
  * Identifies high-Q anti-resonance spike between two mismatched MLCC values and eliminates it below $Z_{\text{target}}$ via optimized ESR/value selection; DC IR-drop plane solver matches full SPICE mesh `< 1%`.

---

## TODO V3-063 — IC Package & 2.5D Interposer Co-Design (`ep-packager`)

* **Target Folders/Files:** `crates/ep-kernel/ep-packager/src/lib.rs`, `crates/ep-kernel/ep-packager/src/epic.rs`, `crates/ep-kernel/ep-packager/src/alu_signoff.rs`, `crates/ep-kernel/ep-packager/src/package_rlgc.rs` *(new)*.
* **Governing Package & Interposer Physics:**
  * Parametric 3D models for **QFN, BGA, WLCSP, wirebond loops (JEDEC profile), flip-chip C4 bumps, and 2.5D silicon interposer TSVs + RDL traces**.
  * Extract full coupled mutual-inductance/capacitance matrices ($L_{ij}$ via Neumann integral / partial-element inductance, $C_{ij}$ via Track 3 EM) quantifying Simultaneous Switching Noise (SSN / ground bounce $V_{\text{bounce}} = L_{\text{gnd,eff}} \frac{dI}{dt}$), TSV substrate coupling loss, and junction-to-board/case thermal resistance ($\theta_{JB}, \theta_{JC}$).
* **Hard Physical Invariants:**
  * Positive-definite inductance matrix $L \succ 0$ and symmetric Maxwell capacitance matrix $C$; exact port mapping between silicon die pads (Track 5) and PCB footprint balls (Track 7).
* **Quantitative Acceptance Oracles:**
  * Wirebond loop self-inductance agrees with analytic Rosa/Greenhouse formula ($\approx 0.8\text{–}1.0\text{ nH/mm}$) within `< 5%`; full Die -> BGA Package -> 4L PCB SSN simulation captures ground-bounce collapse when ground-ball ratio is reduced.

---

## TODO V3-064 — Complete Open CAD Interchange & Production Fab Package Exporter

* **Target Folders/Files:** `crates/ep-kernel/ep-pcb/src/eda_exchange.rs`, `crates/ep-kernel/ep-pcb/src/manufacturing.rs`, `crates/ep-kernel/ep-pcb/src/step_io.rs`, `crates/ep-kernel/ep-pcb/src/ipc2581.rs` *(new)*, `crates/ep-kernel/ep-pcb/src/zip_writer.rs`.
* **Governing Open Standards:**
  * Lossless bidirectional open S-expression schematic & PCB layout interchange (all 2L–16L layers, arcs, zones, diff-pairs, footprints, net classes).
  * Production fabrication bundle generator emitting:
    * **Gerber RS-274X / Gerber X2** (copper, soldermask, paste, silkscreen, board outline with `%TF` layer attributes and aperture macros).
    * **Excellon** plated & non-plated drill + slot routing files.
    * **IPC-2581** unified XML manufacturing/assembly/stackup archive.
    * Pick-and-place centroid CSV, BOM CSV, and **STEP AP214/AP242** 3D mechanical assembly with exact component heights + board cutouts + SHA-256 `MANIFEST.sha256`.
* **Hard Invariants:**
  * Round-trip import -> export -> re-import preserves 100% of pads, tracks, vias, nets, and board geometry to `<= 1 nm` DBU tolerance.
* **Fail-Closed Negative Controls:**
  * Exporting a board with blocking DRC=fail (shorts/opens) requires explicit `allowUnverifiedDraft` flag and stamps `UNVERIFIED_DRAFT` in manifest metadata.
* **Quantitative Acceptance Oracles:**
  * Automated parsers validate every emitted Gerber X2 aperture/polygon, Excellon drill coordinate, IPC-2581 XML schema, and STEP B-rep solid without errors.

---

## TODO V3-065 — Closed-Loop Mixed-Signal Firmware–Power-Electronics–Thermal Co-Simulation

* **Target Folders/Files:** `crates/ep-kernel/ep-mixed/src/scheduler.rs`, `crates/ep-kernel/ep-mixed/src/adc_bridge.rs`, `crates/ep-kernel/ep-mixed/src/dac_bridge.rs`, `crates/ep-kernel/ep-mixed/src/multiphysics.rs`, `crates/ep-kernel/src/live_mcu_cosim.rs`.
* **Governing Hybrid Synchronization Physics:**
  * Deterministic `u64` picosecond event-driven digital/MCU clock synchronized with adaptive-step `ep-circuit` transient MNA (`V3-022`) and `ep-thermal` transient heating:
    * MCU PWM timer output -> rail-referenced Norton gate-driver bridge -> nonlinear power MOSFET + freewheeling diode + LC filter + resistive/motor load -> switching & conduction Joule heating -> die/PCB temperature rise -> temperature-dependent $R_{DS(\text{on})}(T)$ -> analog RC sense filter -> SAR ADC sample-and-hold -> firmware PID ISR updating next-cycle PWM duty.
  * **Exact Secant Event Rollback:** Whenever a continuous analog node crosses a digital comparator/interrupt/Schmitt threshold inside a macro step $[t_n, t_{n+1}]$, roll back MNA state to exact crossing $t^* \in (t_n, t_{n+1})$ to `< 1 ps` before firing the MCU interrupt.
* **Hard Physical Invariants:**
  * Average input power minus output load power equals integrated semiconductor + inductor + trace thermal dissipation within `< 1%` energy balance over steady-state PWM cycles.
* **Quantitative Acceptance Oracles:**
  * Compiled MCU PID firmware regulates a nonlinear synchronous buck converter to target $V_{\text{out}} = 3.30\text{ V} \pm 2\%$ under a $2\times$ load step, while accurately triggering over-temperature / over-current protection ISR when load shorts.