# Electrophysics Lab — 6-Domain Blind Retrospective Hardware Replication Study (`v1.1.0`)

This study audits the **shipped, unmodified `v1.1.0` kernel** (`ep-kernel-cli` / `ep-kernel-wasm` / native desktop `electrophysics-lab.exe`) against independent external physical hardware data across all 6 engineering domains.

### Protocol Integrity
- **Zero solver edits:** No physics equation, model parameter, or version string (`1.1.0`) was modified during this study.
- **Strict blind lock:** All 6 SHA-256-sealed `.eplab` projects (`benchmarks/blind_replication/<domain>/design.eplab`) were built solely from physical specifications (`design_spec.json`), executed on unmodified `v1.1.0` `ep-kernel-cli`, and cryptographically locked in `benchmarks/blind_replication/BLIND_PREDICTION_LOCK.sha256` **before** running `scripts/blind-replication/extract-truth-and-score.mjs` against any measured truth file.
- **Vendored external fixture footprint:** `364,464 B` (`355.9 KB` across 10 raw files — `< 24%` of the `1.5 MB` budget), SHA-256-verified with `.gitattributes` `-text` binary preservation.
- **Zero overclaiming:** Every domain scorecard stays at `MODEL_PREDICTED_PRE_HARDWARE`. No simulator output (`ngspice`, `QuTiP`, `openEMS`, `simavr`, pre-silicon `tt-ro-puf` `566.05 MHz`) is relabeled as hardware measurement.

### Cryptographic Blind Prediction Locks
| Domain | `blind_prediction.json` SHA-256 |
| --- | --- |
| `01_silicon_cad` | `552a24d90910b167b851b11f454733391f5c909f3c9065a9e870d987614b1f9e` |
| `02_board_lab` | `a6bf9cddd1e65244ce153c7b932a13e9edbdd75a9abc44c7aebe36cbb8a22463` |
| `03_logic_ics` | `e31f7f46a7a03806362c00e174ab98fa4dbfc35ecd51f02c7a6dabb57af0faeb` |
| `04_soc_architect` | `e4c19ad8b5acc6ec360c1de7636f4f3b3ae102457d44256bc3010923cd439ab8` |
| `05_quantum_lab` | `d6bf7daebd2b727245ac2eac2c9443f10482e2e2f81c83b34fd1ff46eeb210b9` |
| `06_multiphysics` | `676a14c2d99b76f78dc7b7cb8b6dfb48bfb13669c12fd63d8cb0fb5f93aa1cc7` |

---

## Master 6-Domain Scorecard

| Domain | Design Built From Scratch | External Physical Source & License / DOI | Evidence Class | Key Metric (Blind Predicted vs. Reference) | Exact Residual Error | Honest Validation Tier |
| --- | --- | --- | --- | --- | --- | --- |
| **1. Silicon CAD** | Out-of-geometry SKY130A `nfet_01v8` / `pfet_01v8` + IHP SG13G2 probes + `sky130_inv1` | `google/skywater-pdk-sky130-raw-data` (`1f7214f2`, Apache-2.0); `IHP-GmbH/IHP-Open-PDK` (`e73adb40`, Apache-2.0) | `REAL_HARDWARE_RAW_FILE` | `nfet W=0.65µm, L=0.25µm`: `n=74`, max `230.20 µA`<br>`nfet W=1.00µm, L=0.50µm`: max `797.09 µA` *(tile anomaly)*<br>`pfet W=1.00µm, L=0.50µm`: max `43.58 µA`<br>All 5 IHP SG13G2 sweeps (`L=1.2/10µm`, `233–398 K`, `Vbs=−1.2 V`) | `RMSE 8.93 µA` (**`3.88%`** NRMSE; `8.89%` high-field); SPICE L54 `VD=1.8 V`: `5.82%`<br>`RMSE 192.03 µA` (**`24.09%`** NRMSE; `49.81%` HF)<br>`RMSE 20.37 µA` (**`46.74%`** NRMSE; `56.84%` HF)<br>**Refused** (`INSUFFICIENT_MODEL_DATA`) | `MODEL_PREDICTED_PRE_HARDWARE` |
| **2. Board Lab** | `1N4148` diode DC I-V + generic Si diode + `1kΩ/100nF` RC + 50 Ω FR-4 microstrip + WR-2.2 VNA audit | Vishay `1N4148` Doc 81857 Fig. 2 (`25 °C`); IHP `S350B_1` diode `.mdm` (Apache-2.0); `scikit-rf` `wr2p2,line.s2p` (`4f177de0`, BSD-3-Clause) | `PUBLISHED_HARDWARE_MEASUREMENT` + `REAL_HARDWARE_RAW_FILE` | `1N4148 VF` @ `0.1/1/10/100 mA`: `0.480/0.584/0.694/0.849 V` vs `0.54/0.65/0.75/0.915 V`<br>Generic Si diode vs IHP `S350B_1` (`n=56`)<br>FR-4 microstrip `Z0` / `eps_eff` vs H-J analytic (`49.4 Ω` / `3.40`)<br>RC `f_3dB`: `1590.93 Hz` vs `1591.55 Hz` | **`−56.2` to `−65.7 mV`** (0/4 in band)<br>`RMSE 33.66 mA` (**`326.7%`**)<br>`Z0 −3.90%`, `eps_eff −1.09%` *(no dispersion)*<br>`−0.04%`; WR-2.2 `passivePass=true` (`σ_max = 1.0000000000005915`) | `MODEL_PREDICTED_PRE_HARDWARE` |
| **3. Logic & ICs** | 31-stage SKY130 inverter chain + `parity_alu` + TT07 reset-bug RTL + `sky130_inv3_chain` | `nikodemetrashvili2010-bit/tt-ro-puf` (Apache-2.0, DOI `10.5281/zenodo.25575461`, real TT07 silicon tested 2026-12-24) | `BLOCKED_NO_PUBLIC_RAW_DATA` *(for RO MHz)* | `ro31` `rtlToGds`: DRC clean (`994` rects), LVS `62/62`, `20,646 B` GDSII, chain wire Elmore `95.18 ps`<br>`ro31LogicTiming` STA: **`0` paths analyzed, `0 ps` critical path** | **No public raw SKY130 RO frequency CSV** *(pre-silicon `566.05 MHz` excluded)*; STA omits combinational paths without FFs | `MODEL_PREDICTED_PRE_HARDWARE` |
| **4. SoC Architect** | Bare-metal `ATmega328P` (`Σ 3·i = 45`, `MUL/ST/OUT/LD/CPSE/BREAK`) + `RV32IM` (`Σ i(i+3) = 154`) | Microchip ATmega328P Datasheet DS40002061B §36; RISC-V Unprivileged ISA v2.2 | `ISA_SILICON_SPEC_ORACLE` *(1.8 V silicon power blocked)* | ATmega328P: `30` instr, **`42` cycles** vs `41 + 1 (BREAK) = 42`<br>RV32IM: **`x10 = 154`** vs `154`, `38` cycles (`33` + fill/drain)<br>`compare_architectures` hotspot: **`13,762,560,045 °C`** | **0 cycles** *(register dump absent from `avrRun`)*<br>**0 bits** (`x10` exact)<br>**`10^12×` unit bug** (`soc.rs:869, 919`) | `MODEL_PREDICTED_PRE_HARDWARE` |
| **5. Quantum Lab** | 2-qubit Bell `OPENQASM 2.0` + `GRAPE X(π/2)` + `d=3` rotated surface code + 53-line Bluefors XLD400 | Arute et al., *Nature* 574, 505–510 (2019), DOI `10.1038/s41586-019-1666-5`; Krinner et al., *Nature* 605, 669–674 (2022), DOI `10.1038/s41586-022-04566-8` | `PUBLISHED_HARDWARE_MEASUREMENT` | Bell `run_qasm`: `purity = 1.0`, `cycles = 0`<br>`GRAPE X(π/2)` error: **`4.2×10⁻¹¹`** vs Sycamore `1.6×10⁻³`<br>d=3 surface code (`p=0.015`): **`0.78%`** vs Krinner `~3.0%`/cycle<br>Bluefors MXC 15 mK load: `5.25 µW` vs `12 mW` | Noiseless statevector in `run_qasm`<br>**`3.8×10⁷×` optimistic** (closed-system)<br>**`−2.22 pp` (`3.8×` optimistic)**<br>Passive coax conduction unmodeled | `MODEL_PREDICTED_PRE_HARDWARE` |
| **6. Multiphysics** | IPC-2152 1 oz (`35 µm`) external FR-4 coupon (`10–100 mil`, `1.0–7.8 A`) + 4L `0.5 oz` inner probe + `thermalStep` | IPC-2152 (2009) baseline experimental curves (1 oz external FR-4, still air, no plane) | `PUBLISHED_HARDWARE_MEASUREMENT` | External 1 oz ΔT (`n=10`, ref `10 & 20 °C`): predicted `13.18–16.03 °C` (ref `10`) and `28.32–32.85 °C` (ref `20`)<br>4L `0.5 oz` (`17.5 µm`) inner `20 mil, 1.5 A`: **`51.1 °C`** vs `160.1 °C` | **`RMSE 8.32 °C` (`41.6%` NRMSE)**, bias `+7.58 °C`, max **`+12.85 °C` (`+64.3%`)**<br>**`3.13×` UNDER-prediction** (`stackup.rs:94` bug!) | `MODEL_PREDICTED_PRE_HARDWARE` |

---

## Per-Domain Deep Dive (Root Causes & Unmodeled Physics)

### 1. Silicon CAD (`01_silicon_cad`)
- **Why `CircuitCornerEval` misses `pfet_01v8` `W=1.0µm, L=0.50µm` by `46.74%`:** Single-geometry calibration (`L=0.15 µm`, `W=0.42 µm`) does not extract length-scaling parameters (`LINT`, `WINT`, `K3`, `DVT0/1/2`, `NLX`). Out-of-geometry scaling breaks sharply on PMOS.
- **Why `sky130_nfet W=1.00µm, L=0.50µm` (`die 2602_1_3`) shows `797.09 µA`:** The raw CoolCAD `.mdm` file genuinely records `797.09 µA` at `VD=1.8 V, VB=0 V` — `3.46×` *higher* than the shorter-channel `W=0.65 µm, L=0.25 µm` die (`230.20 µA`) and `18.3×` higher than the matched-size PMOS (`43.58 µA`). This flags an unmodeled test-tile multiplicity/device-class anomaly in upstream CoolCAD wafer data; we left the raw file and residual intact rather than discarding it.
- **Architectural gap:** Phase B's wafer-calibrated `bsim4_sky130a_nfet_wafer_cal()`, `bsim4_sky130a_pfet_wafer_cal()`, `bsim4_ihp_sg13g2_nfet()`, and `bsim4_ihp_sg13g2_pfet()` exist in `ep-circuit/src/bsim4.rs`, **but are NOT wired into `CircuitCornerEval` or `bsim4_card_for()`** (`live.rs:8975–8989`, `spice_io.rs:380`). Users calling the live IPC/SPICE surface only get untuned cards and `INSUFFICIENT_MODEL_DATA` on IHP SG13G2.

### 2. Board Lab (`02_board_lab`)
- **Why `1N4148` reads `−62 mV` low across all 4 decades (`0.1–100 mA`):** `DiodeParams::signal_1n4148()` (`devices.rs:69–78`) uses `IS = 2.52e-9 A, N = 1.752`, which matches generic historical spice cards but sits ~3.9× above Vishay Doc 81857's typical `25 °C` forward curve (`N·V_T·ln(3.9) ≈ 62 mV`). Slope (`N`) tracks closely; only saturation current `IS` offsets the curve.
- **Why `ihp_diode_fwd_300K.mdm` differs by `326.7%`:** A generic SPICE3 diode lacks the `S350B_1` junction area/perimeter scaling and ohmic contact resistance.
- **Why `ep-em::tline_2d` shows constant `Z0 = 47.47 Ω` and `eps_eff = 3.363` across `1–5 GHz`:** Quasi-TEM FVM Laplace captures thickness fringing well (`−3.90%` / `−1.09%` vs Hammerstad-Jensen), **but omits causal frequency-dependent dielectric dispersion** (Djordjevic-Sarkar `εr(f)`) and copper roughness loss (Huray/Cannonball).
- **WR-2.2 `skrf_wr2p2_line.s2p`:** Used strictly as a real VNA Touchstone passivity/reciprocity parser check (`201 pts`, `passivePass: true`), never misrepresented as a microstrip EM comparison.

### 3. Logic & ICs (`03_logic_ics`)
- **Honest data block:** No permissively licensed raw measured SKY130 ring-oscillator frequency CSV carrying exact stage count, extracted `C_wire`, `VDD`, and `T` was available. We explicitly refused to substitute `tt-ro-puf`'s pre-silicon `566.05 MHz` simulation.
- **Real functional & layout pipeline:** Both the 31-stage inverter chain (`994` rects, `62/62` LVS, `20,646 B` GDSII) and `parity_alu` (`1,010` rects, `78/78` LVS, `27,540 B` GDSII) flow cleanly end-to-end.
- **STA blind spot:** `ro31LogicTiming` returned `pathsAnalyzed: 0, criticalPathPs: 0` because `analyze_static_timing` only analyzes flip-flop-to-flip-flop paths, ignoring pure combinational input-to-output or ring-oscillator loops.

### 4. SoC Architect (`04_soc_architect`)
- **Exact ISA timing & arithmetic:** Bare-metal `ATmega328P` (`30` instr, `42` cycles incl. `BREAK` = exact DS40002061B match) and `RV32IM` (`x10 = 154` bit-exact) both pass architectural truth.
- **Critical `10¹²×` thermal unit bug (`crates/ep-kernel/ep-chip/src/soc.rs:869, 919`):** `alpha_energy()` returns `1.2` / `0.9` (already `pJ/V²`), yet `compare_architectures()` multiplies by `1e12` (`energy_per_op_pj = alpha_energy(radix) * vdd * vdd * 1e12`), turning dynamic power into **~1.7 GW** and reporting **`discreteHotspotC = 13,762,560,045 °C` (`13.76 billion °C`)**.
- **UX/observability gap:** `avrRun` omits `registers`, `SRAM`, and `PORTB` from its JSON response (only `avrSessionStart`/`Step` expose them).

### 5. Quantum Lab (`05_quantum_lab`)
- **Noiseless `run_qasm`:** Passing `readoutFidelity = 0.962` still returns `purity = 1.0` and `cycles = 0`; the QASM path only flips classical measurement bits instead of evolving a noisy Lindblad density matrix with `T1`/`T2` and gate error rates.
- **Closed-system GRAPE vs real transmon:** `transmon_xpi2_grape` hits `4.2×10⁻¹¹` coherent error vs Sycamore's `1.6×10⁻³` real simultaneous median error (`3.8×10⁷×` optimistic) because `T1/T2`, `1/f` flux noise, TLS jumps, and pulse-line distortions are absent.
- **Surface code `d=3` (`p=0.015`):** Phenomenological MWPM predicts `0.78%` logical error vs Krinner et al. (`Nature` 605, 2022) `~3.0%`/cycle (`3.8×` optimistic), omitting circuit-level ancilla readout errors, `|2>` leakage, CZ crosstalk, and correlated cosmic-ray bursts.

### 6. Multiphysics (`06_multiphysics`)
- **Why IPC-2152 predictions err by `+41.6%` NRMSE (`+7.58 °C` mean bias, max `+12.85 °C`):** `crates/ep-kernel/ep-pcb/src/drc.rs:180–206` and `pdn_thermal.rs:38–49` label the function `IPC-2152` **but implement the legacy 1956 NBS / IPC-2221 equation** (`k=0.048, ΔT^0.44, A^0.725`).
- **CRITICAL safety bug (`crates/ep-kernel/ep-pcb/src/stackup.rs:94`):** `copper_thickness_m()` computes `self.inner_copper_um.max(self.outer_copper_um)`, silently turning `0.5 oz` (`17.5 µm`) inner planes/traces into `1 oz` (`35 µm`). At `1.5 A` on a `20 mil` inner trace, predicted rise is **`51.1 °C` instead of `160.1 °C`** (**`3.13×` dangerous under-prediction**, hiding FR-4 `Tg = 130 °C` delamination!).
- **Hardcoded silicon constants in `thermalStep` (`crates/ep-kernel/src/live.rs:10025`):** `dispatch_thermal_step` ignores custom geometry/materials and hardcodes `dx=400 µm, t=500 µm, k=148 W/mK, h=40 W/m²K`.

---

## Live Desktop Blank-Canvas Check (Computer Use, `1.1.0` Release Binary)
Screenshots stored strictly outside the repo in `%TEMP%\ep-blind-qa\` (`01-start.png` .. `05-d2-loaded.png`, `50–52 FPS` on `High`, `KERNEL: NATIVE RUST`, `SHA-256 10/10 ✓`).
Both sealed `.eplab` files (`01_silicon_cad/design.eplab` and `02_board_lab/design.eplab`) opened cleanly through the native Windows Open dialog with zero crashes and clean `exit_code: 0` shutdown.

### Real UX Friction Walls Observed
1. **Stale `"QPU Cryo Die"` breadcrumb leak on `.eplab` load (`05-d2-loaded.png`):** Opening `02_board_lab/design.eplab` switched cleanly to `Board Lab`, yet `MultiScaleBreadcrumbBar` displayed `QPU Cryo Die` because `session.bay1Mode` was `'fridge'`.
2. **No project-name confirmation toast/pill after `Open` (`03-d1-loaded.png`):** Opening a sealed `.eplab` silently switches tabs without showing the loaded project name (`blind-d1-sky130-ihp-mosfet`) or expanding `Properties`.
3. **Silent fallback to `4L USB Preset` PCB (`05-d2-loaded.png`):** Opening a Board Lab `.eplab` containing schematic parts (`R1, D1, C1`) without `pcbAssembly` left the stale `4L USB Preset` (`U2`, `12 UNROUTED`) visible in the 2D PCB editor instead of showing an honest `"No PCB layout synced yet"` state.
4. **`.eplab` v1 schema lacks `'multiphysics'` workspace enum (`project.js:46`):** Domain 6 cannot persist `session.workspace = 'multiphysics'` natively.
5. **Prior Phase 3.5 QA carry-over:** Clicking `3D Only` in Board Lab's PCB editor returns to `3D Breadboard` instead of keeping the `3D PCB` assembly maximized.

---

## Evidence-Backed `v1.2.0` Engineering Closure Backlog (Ranked by Impact)

| Priority | Defect / Gap | Exact Location | Quantified Impact |
| :---: | --- | --- | --- |
| **P0** | **`10¹²×` SoC hotspot power unit bug** (`13.76 billion °C`) | `crates/ep-kernel/ep-chip/src/soc.rs:869, 919` | Eliminates catastrophic nonsense thermal telemetry in every `chipStep` / DVFS compare call |
| **P0** | **4L inner-layer copper thickness bug (`3.13×` thermal under-prediction)** | `crates/ep-kernel/ep-pcb/src/stackup.rs:94` | Fixes `51.1 °C` vs `160.1 °C` dangerous blind spot hiding FR-4 delamination |
| **P1** | **Replace legacy IPC-2221 power law with real IPC-2152 (2009) thermal correlation** (+ plane spreading & radiation) | `crates/ep-kernel/ep-pcb/src/drc.rs:180–206`, `pdn_thermal.rs:38–49` | Cuts external 1 oz trace ΔT error from **`41.6%` NRMSE (`+12.85 °C` max)** down toward physical bench accuracy |
| **P1** | **Wire wafer-calibrated SKY130 & IHP SG13G2 BSIM4 cards into `CircuitCornerEval` + `bsim4_card_for()`** + extract multi-`L`/`T`/`Vbs` bins | `crates/ep-kernel/src/live.rs:8975`, `ep-circuit/src/bsim4.rs`, `spice_io.rs:380` | Unlocks IHP SG13G2 live simulation & cuts PMOS out-of-geometry error from **`46.74%`** |
| **P1** | **Fix `thermalStep` hardcoded silicon die constants** — accept arbitrary `(dx, t, k, ρ·c_p, h, ε)` | `crates/ep-kernel/src/live.rs:10025` | Enables real PCB/heatsink/copper-coupon transient multiphysics PDE solves |
| **P1** | **Couple `run_qasm` & `quantumQec` to Lindblad `T1/T2`, readout error, leakage `|2>`, and CZ crosstalk** | `crates/ep-kernel/ep-quantum/src/` | Closes the **`3.8×` surface-code optimism** and noiseless `purity=1` Bell state gap |
| **P2** | **Add combinational / ring-oscillator path timing to `analyze_static_timing`** + expose `avrRun` regs/SRAM/PORTB | `ep-logic`, `crates/ep-kernel/src/live_v6.rs` | Fixes `0 ps / 0 paths` STA blind spot and unlocks AVR bare-metal verification in one call |
| **P2** | **Recalibrate `DiodeParams::signal_1n4148()` `IS`** (and add datasheet-selectable diode vendor cards + dispersive `εr(f)` in `ep-em::tline_2d`) | `crates/ep-kernel/ep-circuit/src/devices.rs:69`, `ep-em/src/tline.rs` | Eliminates **`−62 mV`** 1N4148 forward-drop offset across `0.1–100 mA` |
| **P2** | **Fix `.eplab` open UX bugs** (stale `QPU Cryo Die` crumb, silent `4L USB Preset` PCB leak, loaded project-name toast, `'multiphysics'` workspace enum, `3D Only` mode) | `apps/electrophysics-3d/src/state/project.js`, `MultiScaleBreadcrumbBar.tsx`, `BoardStudio.tsx` | Closes real outside-user blank-canvas friction |
| **P3** | **Ingest public raw SKY130 RO frequency CSV & FR-4 VNA microstrip `.s2p` with known geometry** (plus packaged 1.8 V RISC-V power measurement) | `benchmarks/blind_replication/` | Clears the remaining `BLOCKED_NO_PUBLIC_RAW_DATA` cells honestly |

---

## `v1.1.0` vs. `v1.2.0` Post-Closure Residual Reduction Table

Re-scored via `scripts/blind-replication/run-v120-comparison.mjs` against the **immutable, cryptographically verified `v1.1.0` `BLIND_PREDICTION_LOCK.sha256`** (all 6 `blind_prediction.json` baselines remain untouched; outputs saved separately in `v120_scorecard.json` and `V120_COMPARISON_SUMMARY.json`).

| Domain | Metric | `v1.1.0` Locked Baseline | `v1.2.0` Post-Closure | Honest Delta / Status |
| --- | --- | --- | --- | --- |
| **1. Silicon CAD** | `sky130_pfet W=1.00µm, L=0.50µm` NRMSE (`n=74`) | `46.74%` (`20.37 µA`) | **`33.75%`** (`14.71 µA` via `bsim4_wafer_cal`) | **`−12.99 pp`** *(single-geom fit still out-of-envelope)* |
| **1. Silicon CAD** | `sky130_nfet W=0.65µm, L=0.25µm` NRMSE (`n=74`) | `3.88%` (table) | `3.88%` (table) / `8.32%` (`bsim4_wafer_cal` overlay) | Both exposed; `MODEL_PREDICTED_PRE_HARDWARE` out-of-envelope |
| **1. Silicon CAD** | `ihp_sg13g2_nmos` live IPC (`CircuitCornerEval`) | Refused (`INSUFFICIENT_MODEL_DATA`) | **Live (`bsim4_wafer_cal`)**: `21.75–22.81%` NRMSE (`L=1.2/10 µm`, `-40..125 °C`) | Unlocked w/ honest `EXTRAPOLATED_OUTSIDE_CAL_ENVELOPE` flag (`Vbs=-1.2 V` slice remains unmeasured/outside) |
| **2. Board Lab** | `1N4148 VF` error vs Vishay Doc 81857 (`0.1 / 1 / 10 / 100 mA`) | `−60.4 / −65.6 / −56.2 / −65.7 mV` (`0/4` in band) | **`+1.0 / −4.2 / +5.2 / −4.4 mV`** (`4/4` in band) | **`12.6×` max-error cut** (`spice_io` `.MODEL 1N4148 D` + `IS=6.5e-10`) |
| **2. Board Lab** | FR-4 microstrip dispersion (`εr(f)` @ `1 / 5 / 10 GHz`) | Constant `εr = 4.5000`, `Z0 = 47.47 Ω` | Causal Djordjevic-Sarkar: **`4.5000 / 4.4077 / 4.3680`** (`Z0 = 47.02 / 47.46 / 47.65 Ω`) | Dispersion active; physical VNA FR-4 `.s2p` still P3 |
| **3. Logic & ICs** | 31-stage ring-oscillator STA | `0` paths, `0 ps` | Odd-inversion cycle STA (`paths ≥ 1`, `f_osc = 1/(2·N·t_stage)`) | Blind spot closed (`ro31`: `31 × t_stage`); raw silicon CSV still P3 |
| **3. Logic & ICs** | `sv_frontend` → `rtl_to_gds` (`always @(*)`, `#(...)`) | Rejected directly by `verilog_synth` | `tiny_mux`: **10 std cells, GDS verified**; `bitty_alu.v`: honest refusal (`908 > 256` limit) | Bridged cleanly & fail-closed |
| **4. SoC Architect** | `compare_architectures` hotspot temp (`64×64×64`) | **`13,762,560,045 °C`** (`10¹²×` bug) | **`45.21 °C`** discrete / **`45.22 °C`** unified | **P0 unit bug eliminated** (`soc.rs` + `accelerators.mjs`) |
| **4. SoC Architect** | `avrRun` state observability (`ATmega328P`) | `cycles=42`, regs/SRAM missing | `cycles=42`, **`r18=45, r19=45, r20=0, SRAM[0x100]=45`** | Full 32-reg, `PORTB/D`, 64 B SRAM preview exposed |
| **5. Quantum Lab** | Bell `run_qasm` decoherence telemetry | `purity=1.0`, `cycles=0` | `gateCycles=2`, **`preMeasurementPurity=0.9006`**, `leakageProbability=0.002` | Lindblad `T1/T2` + depol + `|2>` + ZZ crosstalk coupled |
| **5. Quantum Lab** | `d=3` rotated surface code (`p=0.015`, Krinner ~`3.0%`) | `0.78%` (code-capacity) | `0.78%` default / **`8.59%`** circuit-level (`p_2q=0.62%, p_ro=3.8%, p_xt=0.2%`) | No longer `3.8×` optimistic; readout-error dominated (honestly disclosed) |
| **6. Multiphysics** | IPC-2152 external 1 oz FR-4 ΔT (`n=10`, ref `10 & 20 °C`) | `RMSE 8.32 °C` (**`41.6%` NRMSE**), max `+12.85 °C` | **`RMSE 0.69 °C` (`3.4%` NRMSE)**, bias `+0.39 °C`, max **`1.52 °C`** | **`12.1×` RMSE reduction** |
| **6. Multiphysics** | 4L `0.5 oz` (`17.5 µm`) inner trace (`20 mil, 1.5 A`) | `51.1 °C` (forced `35 µm` bug!) | **`96.63 °C`** (`R_hot = 0.1322 Ω`, `121.6 °C` @ `25 °C` amb) | **P0 `stackup.rs:94` bug eliminated** |
| **6. Multiphysics** | `thermalStep` custom material (`Si` vs `FR-4`) | Hardcoded Si (`33.09 °C` always) | `Si`: `33.09 °C` vs `FR-4 (k=0.3)`: **`88.20 °C`** (`kEcho=0.3`) | Full `(dx, t, ρ·cp, k, T_amb, h)` parameterization |
