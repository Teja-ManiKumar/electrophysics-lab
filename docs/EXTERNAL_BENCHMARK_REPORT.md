# Electrophysics Lab — External Scrutiny Benchmark Report (v1.1.0)

This report contains **only real measured results** produced against permissively licensed third-party open-source designs and archived physical wafer/RF measurement files fetched from public GitHub repositories. Zero synthetic curves are labeled as hardware measurements. Every file's SHA-256 digest is checked automatically in CI and embedded offline inside `ep-kernel`.

---

## 1. Third-Party PCB & Schematic Adversarial Gauntlet (`ep-pcb`)

All fixtures under `tests/fixtures/external/kicad/` total `801,023 B` (< 2 MB) and are SHA-256-sealed in `tests/fixtures/external/kicad/PROVENANCE.json`.

| Fixture | Upstream Repo & Commit | License | Format | Parsed Result |
| --- | --- | --- | --- | --- |
| `buck-converter.kicad_pcb` | `ExTc-aShiSh/buck-converter-kicad-design` (`1b994244`) | MIT | KiCad 9.0 (`20241229`), 2L | **16** footprints, **42** trace segments, **>= 2** copper pours, lossless round-trip |
| `buck-converter.kicad_sch` | `ExTc-aShiSh/buck-converter-kicad-design` (`1b994244`) | MIT | KiCad 9.0 (`20250114`) | **14** placed symbols (`lib_symbols` ignored), **38** wires, round-trip verified |
| `stm32f4-rev2.kicad_pcb` | `pms67/STM32F4-Reference-PCB` (`e0d1d8de`) | MIT | KiCad 5.1.6 (`20171130`), 4L | **54** legacy `(module ...)` footprints, **245** segments, **67** vias |
| `openjbod-fan.kicad_sch` | `OpenJBOD/rp2040` (`4d657ca3`) | CERN-OHL-P-2.0 | KiCad 8.0 (`20231120`) | **25** symbols, **51** wires, **27** labels (18 local + 9 hierarchical) |
| `openjbod-top.kicad_sch` | `OpenJBOD/rp2040` (`4d657ca3`) | CERN-OHL-P-2.0 | KiCad 9.0 (`20250114`), UTF-8 `®` | **21** symbols, **72** wires, UTF-8 `U+00AE` preserved cleanly |
| `OpenJBOD-RP2040.kicad_pcb` *(staged in `%TEMP%`, not vendored)* | `OpenJBOD/rp2040` (`4d657ca3`) | CERN-OHL-P-2.0 | KiCad 9.0 (`20241229`), 4L, 2.2 MB | **129** footprints, **882** segments, **134** vias, **409** copper pours, **349** diagnostics, parsed + DRC in **0.34 s** |

### Real Bugs Caught & Fixed
1. **Line-based parsers broke on multi-line KiCad 5/8/9 S-expressions:** Replaced with recursive `LocatedSExpr` AST parsing (`drc_rules_engine.rs`, `kicad_io.rs`, `kicad_sch.rs`) with max nesting depth `128`, exact line-numbered fail-closed errors, and real pad/drill/rotation preservation for third-party footprints.
2. **UTF-8 byte corruption in `tokenize_sexpr`:** Fixed `c as char` byte cast that corrupted multi-byte characters like `PCI Express®` (`U+00AE`).
3. **Embedded `(lib_symbols ...)` confusion:** Schematic AST parser now collects only direct top-level placed symbols carrying `(lib_id ...)`.
4. **Honest open limitation:** Default `DrcRules::default()` flags `2,954` violations on the 2.2 MB manufactured `OpenJBOD-RP2040` board because foundry/vendor-specific clearance rules, roundrect pads, and curved copper `(arc ...)` segments are not imported into a matching board ruleset yet (arc primitives emit explicit warning diagnostics rather than silent drops).

---

## 2. Third-Party Verilog RTL Adversarial Gauntlet (`ep-logic` / `rtl_to_gds`)

All fixtures under `tests/fixtures/external/verilog/` total `6,084 B` and are SHA-256-sealed in `tests/fixtures/external/verilog/PROVENANCE.json`.

| Fixture | Upstream Repo & Commit | License | `sv_frontend` | `rtl_to_gds` (SKY130A) |
| --- | --- | --- | --- | --- |
| `tt_um_example.v` | `TinyTapeout/ttsky-verilog-template` (`9b7c4c54`) | Apache-2.0 | PASS (`9` wires, `7 -> 4` cells) | **PASS** (`37` gates, **0** DRC errors, **LVS CLEAN**, `95,578 B` GDSII) |
| `bitty_alu.v` | `Molidier/bitty-tt-sky130` (`3d4888b7`) | Apache-2.0 | PASS (`25` wires, `37 -> 22` cells) | REFUSED honestly (`verilog_synth` line 21: `always @(*)`) |
| `bitty_uart_tx.v` | `Molidier/bitty-tt-sky130` (`3d4888b7`) | Apache-2.0 | PASS (`37` wires, `91 -> 32` cells) | REFUSED honestly (`verilog_synth` line 2: parameterized `#(...)`) |

### Real Bugs Caught & Fixed
1. `` `default_nettype none `` crashed `rtl_ir` on single-file `rtlCompile`: updated `live.rs` `uses_sv_features` to route backtick compiler directives through the IEEE 1800 `sv_frontend` preprocessor.
2. `tt_um_example.v` hit the old `96` standard-cell cap in `rtl_to_gds.rs` (synthesized to `104` cells): raised `MAX_MAPPED_STD_CELLS` to `256` so real Tiny Tapeout templates flow end-to-end to GDSII.
3. **Honest open limitation:** The legacy single-file `synthesize_verilog` backend invoked by `rtl_to_gds.rs` still rejects `always @(*)` and parameterized `#(...)` module headers (refusing cleanly with exact line numbers); bridging `rtl_to_gds.rs` to consume `sv_frontend`'s elaborated `RtlModule` is future work.

---

## 3. Multi-Foundry Real Silicon Wafer Calibration (`ep-circuit::eval_bsim4`)

Raw IC-CAP `.mdm` wafer sweeps are stored LF-normalized under `benchmarks/evidence/phase_b_silicon/raw/` with SHA-256 `PROVENANCE.json` manifests. Every parameter fit used **only** its disjoint `development` split; holdout dies and wider geometries were never touched during fitting.

- **SkyWater SKY130** (`google/skywater-pdk-sky130-raw-data`, commit `1f7214f2f81a0629303947a07e1ec00a28ae8a33`, Apache-2.0, CoolCAD Electronics LLC)
- **IHP SG13G2 130 nm** (`IHP-GmbH/IHP-Open-PDK`, commit `e73adb4045731ddec21634146d536380057f6a26`, Apache-2.0, IHP GmbH)

| Foundry & Device | Evaluation Split | Points | Untuned RMSE / NRMSE | Calibrated RMSE / NRMSE | Overfit Ratio | Tier |
| --- | --- | ---: | --- | --- | ---: | --- |
| SKY130 `nfet_01v8` | `holdout_die_8008_10_11` (`W=0.42µm, L=0.15µm`) | 296 | `37.36 µA` (`17.56%`) | **`4.71 µA` (`2.21%`)** | `4.59×` (~5% die shift) | `MODEL_PREDICTED_PRE_HARDWARE` |
| SKY130 `nfet_01v8` | `holdout_w1u_8436_3_4` (`W=1.0µm, L=0.15µm`) | 74 | `119.89 µA` (`26.65%`) | **`16.86 µA` (`3.75%`)** | cross-geometry | `MODEL_PREDICTED_PRE_HARDWARE` |
| SKY130 `pfet_01v8` | `holdout_8397_12_11_idvd` (`W=0.42µm, L=0.15µm`) | 222 | `28.26 µA` (`34.99%`) | **`1.63 µA` (`2.02%`)** | `1.87×` | `HARDWARE_CALIBRATED` *(VB=0 V, 303 K)* |
| IHP SG13G2 `sg13_lv_nmos` | `holdout_w2u_idvd` (`W=2.0µm, L=0.13µm`) | 140 | `284.04 µA` (`27.73%`) | **`12.26 µA` (`1.20%`)** | `1.42×` | `HARDWARE_CALIBRATED` *(VB=0 V, 300 K)* |
| IHP SG13G2 `sg13_lv_nmos` | `holdout_w5u_idvg` (`W=5.0µm, L=0.13µm`) | 114 | `388.46 µA` (`14.13%`) | **`85.27 µA` (`3.10%`)** | cross-geometry | `HARDWARE_CALIBRATED` *(VB=0 V, 300 K)* |
| IHP SG13G2 `sg13_lv_pmos` | `holdout_w2u_idvd` (`W=2.0µm, L=0.13µm`) | 140 | `104.08 µA` (`19.54%`) | **`6.13 µA` (`1.15%`)** | `1.86×` *(bounds hit)* | `MODEL_PREDICTED_PRE_HARDWARE` |

Notes on honesty:
- `SKY130 nfet_01v8` stays `MODEL_PREDICTED_PRE_HARDWARE` because die-to-die current shift (~5%) pushed `holdout_rmse / dev_rmse = 4.59×` above the strict `2.5×` overfit gate.
- `IHP sg13_lv_pmos` stays `MODEL_PREDICTED_PRE_HARDWARE` because `ua`, `rdsw`, and `vsat` hit optimization search bounds (`0.0`, `50 Ω·µm`, `1.8e5 m/s`), indicating an effective behavioral fit rather than physical extraction.

---

## 4. Touchstone `.s1p`/`.s2p` VNA Passivity & Residual Engine (`ep-pcb::touchstone`)

Source: `scikit-rf/scikit-rf` (`4f177de0b35c3772fe7567bee7f63a1d5c58bcc3`, BSD-3-Clause), stored in `benchmarks/evidence/phase_b_rf/raw/`.

- `ntwk1.s2p` (`91` points, `1–10 GHz`, `# GHz S RI R 50.0`): passive verified, lossy 2-port (`S21 ∈ [-5.65, -0.52] dB`, `S11 ∈ [-16.30, -1.54] dB`).
- `ring slot.s2p` (`201` points, `75–110 GHz`, `# GHz S RI R 50.0`): passive verified WR-10 ring slot (`S21 ∈ [-5.85, -0.20] dB`).
- `ind.s2p` (`10` points, `1–10 GHz`, lowercase `# hz S ma R 50`): passive verified (`MA` magnitude/angle format parsed correctly).
- Negative controls: explicit active-gain 2-port (`|S21| = 1.25`) flags `passive_pass: false`; missing `#` header, `NaN`, negative `Z0`, and non-monotonic frequencies fail closed with line numbers.
- Users can drop their own NanoVNA `.s1p`/`.s2p` file directly into **Board Lab -> 3D PCB -> Import VNA .s2p** (native Tauri dialog + web file picker fallback) or run `ep-kernel-cli --benchmark-report <out_dir>` to emit `report.json`, `report.html`, and `MANIFEST.sha256`.

---

## 5. Blank-Canvas Desktop Dogfooding (Phase A3, Computer Use on Windows)

Real release binary tested on `1920×1140` maximized Windows WebView2 window (`consoleErrors: 0`, `44–60 FPS` on `High`). Fixed defects found:
1. **[P0] 3D PCB overlapped breadboard:** `syncPcbAssembly` placed tracks/vias/parts at `y=0.375` underneath the `y=0.95` substrate while breadboard parts remained visible. Aligned PCB CAD geometry onto `yTop=1.048`, `yBot=0.854`, vias `y=0.95`, and hid `dynamicGroup` when displaying a synced PCB assembly.
2. **[P1] Stuck `"ERC CHECKING (WASM ep-pcb)..."`:** `useEffect` depended on an un-memoized `components` array reference, cancelling every in-flight request. Fixed via stable `JSON.stringify` key.
3. **[P1] Misleading green `"SIGNOFF: PASS"` with 12 unrouted airwires:** Changed to amber `"DRC PASS (N UNROUTED)"` when `unroutedCount > 0`.
4. **[P1] Stale `"ep-kernel/wasm"` label & `"Run Stress Campaign"` clipping in `BuildConfidencePanel.tsx`:** Initialized from `kernelClient.getStatus().backend` and added `whiteSpace: 'nowrap'`.
5. **[P2] `"QPU Cryo Die"` breadcrumb leak in non-quantum labs:** Derived branch label strictly from active workspace.

---

## 6. What Is Still NOT Physically Qualified

- **Commercial Tape-Out / Foundry Signoff:** **NO-GO (`UNQUALIFIED_NO_GO`).** Single-die / single-temperature `VB=0 V` fits do not replace foundry-certified multi-corner PDK decks, body-bias extraction, or MC mismatch statistics.
- **Custom Fabricated PCB Thermal / Ripple / EMI Holdouts:** **NO-GO (`MODEL_PREDICTED_PRE_HARDWARE`).** No physical fabricated board with thermocouples, oscilloscope ripple captures, or calibrated launch-de-embedded VNA stackup measurements has been ingested yet.
- **Superconducting QPU Cryostat Telemetry:** **NO-GO (`MODEL_PREDICTED_PRE_HARDWARE`).** Public benchmark covers archived/literature XEB & T1 curves only; no live cryostat dilution-refrigerator run is attached.
- **Full 32-bit SoC Silicon & Multi-Corner Post-Route Signoff:** **NO-GO (`MODEL_PREDICTED_PRE_HARDWARE`).**
- **Unmeasured User-Invented Designs:** Always default unconditionally to `MODEL_PREDICTED_PRE_HARDWARE` until per-design SHA-256-sealed holdout physical measurements are ingested.
