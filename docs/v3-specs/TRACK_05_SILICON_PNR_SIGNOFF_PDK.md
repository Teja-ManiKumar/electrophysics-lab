# Track 5 Spec — Foundry Silicon Physical Implementation, Hierarchical Signoff & Statistical PDK (`V3-041` – `V3-049`)

**Wave:** Wave 2 | **Primary Crates:** `crates/ep-kernel/ep-chip/src/`, `crates/ep-kernel/src/rtl_to_gds.rs`, `data/reference-library/`
**Reference Benchmark Domain:** Open 130 nm / 180 nm foundry PDK rule decks, hierarchical ASIC RTL-to-GDS physical design flows, and correlated process/mismatch silicon yield statistics.

---

## TODO V3-041 — Complete SKY130A & GF180MCU Foundry Physical Rule Deck (1,700+ Rules)

* **Target Folders/Files:** `crates/ep-kernel/ep-chip/src/foundry_rules.rs`, `crates/ep-kernel/ep-chip/src/drc_geometry.rs` *(new)*, `data/reference-library/`.
* **Governing Geometry & Foundry Physics:**
  * Sweep-line / R-tree 2D orthogonal & 45-degree polygon Boolean engine (`AND`, `OR`, `NOT`, `XOR`, `SIZE/GROW/SHRINK`) operating in exact `i64` nanometer database units (`1 nm DBU`, zero floating-point snapping drift).
  * Ingest the complete SHA-256-sealed SKY130A (and GF180MCU) periphery & core physical rule deck (1,700+ rules):
    * Minimum width, minimum area, minimum enclosed hole area, wide-metal spacing run-length tables, end-of-line spacing, minimum notch fill.
    * Enclosure rules (contact/via-to-metal, poly endcap over diff, NSDM/PSDM over diff, Nwell over Pdiff, HVI/HV well clearances).
    * **Latch-up rules:** Maximum distance from any active diffusion to nearest well/substrate tap (`tap.4` <= 15 µm on SKY130A).
    * **Metal density & slotting:** Sliding-window local metal density ($25\% \le \rho_{\text{met}} \le 75\%$) and wide-bus slotting checks.
    * **Cumulative Plasma Antenna Rules:** Per-layer perimeter/area-to-gate-oxide ratio $R_{\text{ant}} = A_{\text{sidewall,met}} / A_{\text{gate}}$ with cumulative lower-layer stacking and diffusion/diode protection bonus.
* **Hard Invariants:**
  * Every single DRC violation reports `(rule_id, layer, exact_bbox_nm, measured_nm, required_nm, severity)` and overlays directly onto the 2D/3D silicon mask viewer.
* **Fail-Closed Negative Controls:**
  * Intentional single-nm spacing, notch, missing-tap, and unbuffered antenna-wire test structures MUST trigger the exact rule ID (`0` false negatives).
* **Quantitative Acceptance Oracles:**
  * 100% agreement with independent reference foundry DRC checks across primitive standard cells and multi-macro layouts (0 missed real violations).

---

## TODO V3-042 — Hierarchical Floorplanning, Macro Placement, IO Ring & PDN IR-Drop Signoff

* **Target Folders/Files:** `crates/ep-kernel/ep-chip/src/floorplan.rs` *(new)*, `crates/ep-kernel/ep-chip/src/pdn_ir.rs` *(new)*, `crates/ep-kernel/ep-chip/src/power.rs`.
* **Governing Physics & Math:**
  * Hierarchical die-area / core-utilization sizing, standard-cell row generation, macro keepout halos, perimeter IO pad-ring assignment, and multi-layer PDN mesh synthesis (`met1` rails -> `met4`/`met5` power rings & stripes + via-pillar stacks).
  * **Resistive-Mesh Static & Dynamic IR-Drop:** Assemble exact nodal conductance matrix $G_{\text{pdn}} \mathbf{v} = \mathbf{i}_{\text{cell}}(t)$ across all power/ground metal layers and via stacks (`ep_circuit::sparse`) using per-instance switching + leakage currents:
    $$\Delta V_{\text{IR,max}} = \max_k \left(V_{DD} - v_{\text{vdd},k} + v_{\text{vss},k}\right), \quad J_{\text{seg}} = \frac{|I_{\text{seg}}|}{w_{\text{seg}} \cdot t_{\text{metal}}}$$
* **Hard Physical Invariants:**
  * Total current entering voltage-source bumps/pads equals sum of all cell currents within `< 1e-9` relative error.
  * Worst-case IR drop and peak segment current density $J_{\text{seg}}$ feed directly into Track 3 EM reliability and Track 4 STA derating.
* **Quantitative Acceptance Oracles:**
  * Detects starved power stripes (missing via pillars or undersized `met4` width) with exact hotspot coordinates and `< 1%` nodal voltage agreement against full SPICE resistive mesh.

---

## TODO V3-043 — Analytical Global Placement, Legalization & Zero-Skew Clock Tree Synthesis

* **Target Folders/Files:** `crates/ep-kernel/ep-chip/src/placement.rs` *(new)*, `crates/ep-kernel/ep-chip/src/cts.rs` *(new)*, `crates/ep-kernel/ep-chip/src/alu_pnr.rs`.
* **Governing Optimization & Clock Physics:**
  * **Electrostatic / Quadratic Global Placement:** Minimize smooth Log-Sum-Exp half-perimeter wirelength (HPWL) plus 2D FFT/DCT Poisson electrostatic density potential $\Phi(\mathbf{x})$ via Nesterov accelerated gradient descent:
    $$\min_{\mathbf{x}, \mathbf{y}} \sum_{e \in E} \text{WA-HPWL}(e) + \lambda \sum_{i} q_i \Phi(x_i, y_i)$$
  * **Legalization & Detailed Placement:** Row-snapped **Abacus** dynamic-programming legalization (zero cell overlaps, exact site-grid & power-rail orientation alignment, automatic well-tap & endcap insertion) + local optimal-region cell swapping.
  * **Zero-Skew Clock Tree Synthesis (CTS):** Deferred-Merge Embedding (**DME**) algorithm with Elmore/D2M delay-balanced merging segments and clock-buffer slew-bounded insertion minimizing global clock skew $\Delta t_{\text{skew}} = \max(t_i) - \min(t_j)$.
* **Hard Invariants:**
  * Zero cell overlaps, zero out-of-core cells, 100% site-pitch alignment, and deterministic tie-breaking.
* **Quantitative Acceptance Oracles:**
  * Places and CTS-synthesizes 5,000+ standard-cell blocks with `< 15 ps` post-CTS clock skew and `0` legalization overlaps.

---

## TODO V3-044 — Multi-Layer Track-Based Global & Rip-Up-and-Reroute Detailed ASIC Router

* **Target Folders/Files:** `crates/ep-kernel/ep-chip/src/asic_router.rs` *(new)*, `crates/ep-kernel/ep-chip/src/alu_pnr.rs`.
* **Governing Routing Algorithms:**
  * **Global Routing:** 2D/3D Rectilinear Steiner Minimum Tree (RSMT / FLUTE-style lookup + Hanan-grid) decomposition into 2-pin subnets on G-cell congestion grid, resolved via Negotiated-Congestion (PathFinder) history-cost iteration.
  * **Track Assignment & Detailed Routing:** Multi-layer (`li1`, `met1`–`met5`) preferred-direction track router with negotiated rip-up-and-reroute, via-stack minimization, double-cut redundant via promotion, spacing/notch DRC lookahead, and automatic **antenna-diode insertion / top-metal jumper breaking** on long nets.
* **Hard Invariants:**
  * 100% routed nets (`0` opens), `0` shorts, `0` foundry spacing/enclosure/antenna DRC violations after final rip-up pass.
* **Quantitative Acceptance Oracles:**
  * Routes 8-bit, 16-bit, and 32-bit hierarchical ALUs and 2,000+ net RTL blocks with 0 opens, 0 shorts, and 0 DRC violations.

---

## TODO V3-045 — Iterative Physical Timing Closure & Buffering Optimizer

* **Target Folders/Files:** `crates/ep-kernel/ep-chip/src/timing_closure.rs` *(new)*, `crates/ep-kernel/src/rtl_to_gds.rs`.
* **Governing Optimization Loop:**
  * Coupled post-placement / post-CTS / post-route ECO loop querying Track 4 multi-corner STA (`V3-038`):
    1. Max-capacitance & max-slew repair via Van Ginneken repeater buffer-tree insertion.
    2. Setup WNS/TNS repair via sensitivity-guided gate sizing (`_1 -> _2 -> _4`), cell cloning for high-fanout nets, and commutative pin swapping.
    3. Hold-violation repair via minimum-area delay-buffer padding across fast (`FF`) corners without creating setup violations at slow (`SS`) corners.
    4. Incremental Abacus re-legalization and ECO rerouting.
* **Hard Invariants:**
  * Every ECO transform preserves 100% functional equivalence (re-verified by CEC) and DRC=0.
* **Quantitative Acceptance Oracles:**
  * Closes negative setup & hold slack on intentionally under-buffered multi-corner blocks (`WNS >= 0`, `TNS == 0`, `0` slew/cap violations across `SS/TT/FF`).

---

## TODO V3-046 — Hierarchical Layout-to-Netlist Extraction & Graph-Isomorphism LVS

* **Target Folders/Files:** `crates/ep-kernel/ep-chip/src/lvs.rs`.
* **Governing Extraction & Matching Algorithms:**
  * Polygon-connectivity extractor over full foundry mask stack recognizing all 29 SKY130A/GF180 devices (MOSFETs by `poly AND diff` + well/implant ID, BJTs, poly/diff resistors, MIM/VPP capacitors, diodes) with exact geometry extraction ($W, L, AS, AD, PS, PD$).
  * Series/parallel device reduction (merging parallel fingered MOSFETs $W_{\text{tot}} = \sum W_i$, series/parallel resistors & capacitors) with configurable tolerance.
  * Hierarchical bottom-up bipartite graph isomorphism (**Weisfeiler–Lehman color refinement** + backtracking disambiguation with symmetric-pin handling for S/D and passive terminals).
* **Hard Invariants:**
  * Zero false-positive LVS matches on swapped nets, swapped NMOS/PMOS types, wrong $W/L$ beyond tolerance, or shorted rails.
* **Quantitative Acceptance Oracles:**
  * Clean root-level LVS match on hierarchical 8/16/32-bit ALUs + catches 100% of adversarial faults (swapped pin, missing via, bridged rail, wrong transistor width) with exact pinpointed net/device diff.

---

## TODO V3-047 — Layer-Accurate 2.5D/3D Parasitic RC Extraction & Multi-Corner SPEF/SPICE Export

* **Target Folders/Files:** `crates/ep-kernel/ep-chip/src/rcx.rs`, `crates/ep-kernel/ep-chip/src/gdsii.rs`.
* **Governing Parasitic Physics:**
  * Decompose every routed net into wire/via segments and extract:
    * Sheet + via resistance $R_{\text{seg}} = R_\square(T, \text{corner}) \cdot (L_{\text{eff}} / W_{\text{eff}}) + R_{\text{via}} / N_{\text{vias}}$ including corner-square corrections.
    * 2.5D/3D area overlap capacitance $C_{\text{area}}$, upward/downward fringe capacitance $C_{\text{fringe}}$, and distance-dependent lateral coupling capacitance $C_{\text{couple}}(s)$ using exact foundry RCX stack tables + Track 3 3D electrostatic calibration on complex crossings.
  * Emit standards-compliant **IEEE 1481 `.spef`** (min/nom/max corners) and transistor+parasitic **PEX SPICE** (`.pex.spice`).
* **Hard Physical Invariants:**
  * All extracted resistances and capacitances strictly positive and symmetric ($C_{ij} = C_{ji}$); total net capacitance conserved between SPEF and PEX SPICE.
* **Quantitative Acceptance Oracles:**
  * Extracted total net $R$ and $C$ agree within `< 5%` against independent foundry RCX extraction on multi-layer routed cells and ALUs.

---

## TODO V3-048 — Full Hierarchical 8-bit, 16-bit & 32-bit Silicon Signoff Closure

* **Target Folders/Files:** `crates/ep-kernel/ep-chip/src/alu_pnr.rs`, `crates/ep-kernel/src/rtl_to_gds.rs`, `crates/ep-kernel/ep-chip/src/lef_def.rs` *(new)*, `docs/VERIFICATION_STATUS.md`.
* **Governing Signoff Closure:**
  * Directly closes the open `0/6` hierarchical physical ALU gap in `docs/VERIFICATION_STATUS.md`.
  * Implement lossless binary **GDSII v6.0** (`SREF`/`AREF` hierarchy) AND **LEF 5.8 / DEF 5.8** reader/writer.
  * Compile, place, CTS, route, timing-close, and independently verify full **8-bit, 16-bit, and 32-bit hierarchical ALUs** and multi-macro blocks from raw RTL through:
    1. Full Track 5 DRC=0 (including well-taps, metal density, antenna).
    2. Independent root-level transistor LVS=clean against golden gate-level schematic.
    3. Multi-corner RCX `.spef` -> Track 4 STA timing closure (`SS/TT/FF`, `WNS >= 0`) + PDN IR-drop signoff.
    4. Full PEX SPICE transient verification of critical path delay.
* **Quantitative Acceptance Oracles:**
  * 6/6 hierarchical ALUs pass independent top-level DRC=0, LVS=clean, and PEX+STA signoff in CI; GDSII + LEF/DEF round-trips losslessly.

---

## TODO V3-049 — Authentic Statistical PDK Process + Mismatch Monte Carlo Campaign

* **Target Folders/Files:** `crates/ep-kernel/ep-circuit/src/monte_carlo.rs`, `crates/ep-kernel/ep-core/src/yield_report.rs`, `crates/ep-kernel/ep-chip/src/pdk_stats.rs` *(new)*.
* **Governing Statistical Silicon Physics:**
  * Replace synthetic yield placeholders with active correlated foundry statistics (`mc_mm_switch` semantics):
    * **Global die-to-die process vector** $\mathbf{z}_{\text{global}} \sim \mathcal{N}(\mathbf{0}, \Sigma_{\text{proc}})$ (correlated $t_{ox}, \Delta L, \Delta W, V_{th0}, \mu_0, R_\square, C_{\text{ild}}$ across every device on a die).
    * **Independent per-instance Pelgrom local mismatch** per transistor $i$:
      $$\sigma(\Delta V_{th,i}) = \frac{A_{Vth}}{\sqrt{W_i L_i M_i}}, \quad \frac{\sigma(\Delta \beta_i)}{\beta_i} = \frac{A_\beta}{\sqrt{W_i L_i M_i}}$$
  * **High-Sigma Tail Estimation:** Standard Latin Hypercube / Sobol Monte Carlo PLUS **Importance Sampling (mean-shift toward Most Probable Failure Point)** for $4\sigma$–$6\sigma$ SRAM/logic tail failure rates with exact likelihood-ratio weights and Wilson/weighted 95% confidence bounds.
* **Hard Honesty Invariants:**
  * Never report `HARDWARE_CALIBRATED` from foundry PDK cards alone; label clearly as `MODEL_PREDICTED_PRE_HARDWARE` with exact trial counts, Wilson CI `[lo, hi]`, and failure-mode attribution breakdown.
* **Quantitative Acceptance Oracles:**
  * Executes reproducible **4,000-trial primitive + 2,400-trial hierarchical ALU** campaign on native desktop/CI, verifying Pelgrom $1/\sqrt{WL}$ scaling law and finite non-synthetic Wilson 95% CIs.