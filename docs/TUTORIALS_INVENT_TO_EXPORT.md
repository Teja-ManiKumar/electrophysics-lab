# Electrophysics Lab — Invent → Simulate → Stress → Export Tutorials (V3 Reference Gallery)

Every reference invention in [`benchmarks/v3_gallery/`](../benchmarks/v3_gallery/MANIFEST.json) starts from **real, SHA-256-sealed user-format engineering files** (zero preset-name shortcuts) and executes end-to-end inside `crates/ep-kernel/tests/v3_reference_gallery.rs`.

All simulation outputs carry explicit provenance (`MODEL_PREDICTED_PRE_HARDWARE` unless backed by independent held-out physical bench measurements per Law 5). Tier 4 physical fabrication qualification remains `UNQUALIFIED_NO_GO` until lab measurements are ingested.

## Running the Full Regression Gallery

```bash
CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 \
  cargo test -p ep-kernel --test v3_reference_gallery --locked -- --nocapture
```

---

## 1. SKY130A 16-bit Hierarchical ALU (`01_sky130_alu16/`)

- **Inputs:** [`alu16.v`](../benchmarks/v3_gallery/01_sky130_alu16/alu16.v) (Verilog-2005 RTL), [`alu16.sdc`](../benchmarks/v3_gallery/01_sky130_alu16/alu16.sdc) (timing constraints).
- **Invent:** Hierarchical `fa1` → `rca4` → `alu16_top` RTL with registered ADD/SUB/AND/OR/XOR/SLT datapath.
- **Simulate:** Parse and elaborate SystemVerilog/Verilog-2005 + SDC clocks, run hierarchical P&R, 2.5D/3D RCX, and multi-corner STA (`ss`/`tt`/`ff`).
- **Stress:** Execute a 2,400-trial correlated SKY130A process + Pelgrom local-mismatch Monte Carlo campaign (`mc_mm_switch = process_and_mismatch`).
- **Export:** Write and round-trip verify binary GDSII v6.0, LEF/DEF, and IEEE 1481 SPEF (`DRC == 0`, `LVS == clean`).

## 2. SKY130A Bandgap Reference + LDO Regulator (`02_sky130_bandgap_ldo/`)

- **Inputs:** [`bandgap_ldo.cir`](../benchmarks/v3_gallery/02_sky130_bandgap_ldo/bandgap_ldo.cir) (SPICE netlist).
- **Invent:** Diode-referenced resistive bandgap divider biasing a regulated pass stage with output decoupling RC pole.
- **Simulate:** Parse SPICE cards → stiff DC homotopy operating point → AC PSRR Bode sweep (`10 Hz`–`10 MHz`) → adaptive transient load step.
- **Stress:** Run Saltelli/Sobol global variance sensitivity attribution (`bandgap_ptat`) and compute Wilson 95% CI bounds in `PhysicsBuildSuccessReport`.
- **Export:** Emit operating-point, Bode, transient, and `MODEL_PREDICTED_PRE_HARDWARE` yield JSON receipts.

## 3. RV32IMAC + MMU + UART/SPI SoC (`03_rv32_uart_spi_soc/`)

- **Inputs:** [`firmware.hex`](../benchmarks/v3_gallery/03_rv32_uart_spi_soc/firmware.hex) (RV32IM binary hex words), [`soc_spec.json`](../benchmarks/v3_gallery/03_rv32_uart_spi_soc/soc_spec.json) (SoC ports, FPGA pin map, top-level RTL).
- **Invent:** Custom RV32IM compute firmware driving loop accumulation + integer multiplication terminating cleanly on `EBREAK`.
- **Simulate:** Boot firmware on `ep_chip::cpu::Cpu` (`x7 == 296`), then run lockstep RVFI retirement verification (`0` mismatches).
- **Stress:** Execute workload-driven dynamic power + 3D transient thermal DVFS co-simulation (`SocWorkloadKind::CustomRv32`).
- **Export:** Generate and hash-verify synthesizable FPGA top-level wrapper, `.xdc`/`.sdc` constraints, and elaborated Track 4 hierarchy.

## 4. Synchronous Buck Converter 4-Layer PCB + Closed-Loop MCU PID (`04_sync_buck_mcu_pcb/`)

- **Inputs:** [`buck_4l.eppcb`](../benchmarks/v3_gallery/04_sync_buck_mcu_pcb/buck_4l.eppcb) (4-layer Open S-expression PCB), [`buck_pid.hex`](../benchmarks/v3_gallery/04_sync_buck_mcu_pcb/buck_pid.hex) (compiled ATmega328P Intel HEX), [`buck_config.json`](../benchmarks/v3_gallery/04_sync_buck_mcu_pcb/buck_config.json).
- **Invent:** 12 V → 3.30 V, 200 kHz synchronous buck power stage controlled by Timer0 Fast PWM + SAR ADC PI loop + `INT0` fault ISR.
- **Simulate:** Parse & round-trip `.eppcb` (`0 nm` delta), load `buck_pid.hex` strictly via `parse_intel_hex`, and execute closed-loop PWM ↔ MOSFET ↔ thermal ↔ ADC ↔ ISR cycles.
- **Stress:** Apply a `2x` load step (verify `3.30 V ± 2%` regulation and `< 1%` energy residual) and short-circuit OCP fault (verify `INT0` ISR latches `duty = 0`).
- **Export:** Generate DRC-clean 4-layer production bundle (Gerber X2 + Excellon + STEP AP242 + CRC-verified ZIP).

## 5. 8-Layer High-Speed Differential Bus PCB (`05_highspeed_8l_diff_pcb/`)

- **Inputs:** [`stackup_8l.sexpr`](../benchmarks/v3_gallery/05_highspeed_8l_diff_pcb/stackup_8l.sexpr) (8-layer stackup S-expression), [`bus_8l.json`](../benchmarks/v3_gallery/05_highspeed_8l_diff_pcb/bus_8l.json).
- **Invent:** Controlled 100 Ω differential stripline/microstrip channel with back-drilled high-speed vias and multi-value PDN decoupling grid.
- **Simulate:** Evaluate Djordjevic–Sarkar dispersive permittivity, synthesize differential pair geometry, and compare raw vs. back-drilled via-stub resonance.
- **Stress:** Run coupled NEXT/FEXT crosstalk, 10 Gbps PRBS eye/BER bathtub curves, PDN decap anti-resonance optimization below `Z_target`, and O(N log N) DRC+DFM signoff.
- **Export:** Emit impedance synthesis, SI/PI margin reports, and clean signoff DRC/DFM report.

## 6. 2.4 GHz RF Low-Noise Amplifier / Mixer (`06_rf_2p4ghz_lna_mixer/`)

- **Inputs:** [`lna_mixer_2p4g.cir`](../benchmarks/v3_gallery/06_rf_2p4ghz_lna_mixer/lna_mixer_2p4g.cir) (RF SPICE netlist), [`microstrip_match.json`](../benchmarks/v3_gallery/06_rf_2p4ghz_lna_mixer/microstrip_match.json).
- **Invent:** 2.4 GHz LNA + diode down-conversion mixer fed by a 50 Ω microstrip input matching section.
- **Simulate:** Parse RF SPICE netlist and extract 2.4 GHz microstrip RLGC/Z0 via Track 3 2D FVM Maxwell solver.
- **Stress:** Execute two-tone Harmonic Balance (`2.400 GHz` + `2.405 GHz`) to compute fundamental gain, IM3 distortion, and IIP3.
- **Export:** Export and round-trip verify IEEE Touchstone `.s2p` S-parameters via `lab_importers`.

## 7. 2D TCAD Custom Junction / MOSFET → Compact Model → Circuit (`07_tcad_mosfet_to_circuit/`)

- **Inputs:** [`nmos_tcad.json`](../benchmarks/v3_gallery/07_tcad_mosfet_to_circuit/nmos_tcad.json) (2D doping/geometry mesh), [`inverter_stage.cir`](../benchmarks/v3_gallery/07_tcad_mosfet_to_circuit/inverter_stage.cir) (parametric SPICE stage).
- **Invent:** Custom planar NMOS cross-section specifying substrate/source-drain doping, gate oxide thickness, and flatband voltage.
- **Simulate:** Solve coupled 2D Poisson + Scharfetter–Gummel drift-diffusion equations across `V_gs` bias sweep.
- **Stress:** Verify monotonic channel turn-on (`I_d(1.6 V) >> I_d(0.0 V)`) and extract effective `V_th` and transconductance `K_p` from real TCAD IV points.
- **Export:** Substitute extracted compact-model parameters into `inverter_stage.cir` and execute live `ep-circuit` DC transfer verification.

## 8. Multi-Qubit Superconducting Transmon QPU + `d = 17` QEC (`08_transmon_qpu_d17_qec/`)

- **Inputs:** [`transmon_qpu.json`](../benchmarks/v3_gallery/08_transmon_qpu_d17_qec/transmon_qpu.json).
- **Invent:** Transmon + readout resonator geometry, Maxwell capacitance matrix, Josephson inductance, CZ pulse targets, and `d = 17` surface-code error model.
- **Simulate:** Generate parametric multi-qubit layout (DRC=0 + GDSII bytes), run EPR (`sum_rule_err < 1e-9`) & LOM quantization, and synthesize GRAPE CZ pulse (`fidelity > 0.999`).
- **Stress:** Extract bottom-up PTM leakage-hook channels, decode `d = 17` spacetime syndrome graphs with Sparse Blossom, and evaluate coupled cryo electro-thermal-EM QPU yield.
- **Export:** Emit GDSII stream, EPR/LOM parameters, OpenPulse/QASM3 metadata, and `MODEL_PREDICTED_PRE_HARDWARE` yield report.

## 9. Compiled Fault-Tolerant Quantum Chemistry (`09_ft_quantum_chemistry/`)

- **Inputs:** [`h2_lih_integrals.json`](../benchmarks/v3_gallery/09_ft_quantum_chemistry/h2_lih_integrals.json) (ab initio STO-3G one-/two-electron integrals for `H2` and `LiH`).
- **Invent:** Second-quantized molecular Hamiltonians loaded directly from disk without preset builder shortcuts.
- **Simulate:** Map to qubits via Jordan–Wigner and Bravyi–Kitaev transforms and assert `|E_0 - FCI| < 1e-8 Ha` for both molecules.
- **Stress:** Compute Double Factorization + THC compressions, compile real Gidney adder and select-swap QROM fault-tolerant subroutine call graphs, and optimize cryostat Pareto frontier (`optimize_ft_architecture`).
- **Export:** Emit logical resource counts, Toffoli/T totals, and feasible cryostat Pareto designs.

## 10. Acausal Electro-Thermal-Mechanical Actuator + FMI 3.0 Co-Sim (`10_acausal_fmi_actuator/`)

- **Inputs:** [`actuator.epm`](../benchmarks/v3_gallery/10_acausal_fmi_actuator/actuator.epm) (sovereign acausal multiphysics model), [`fmi3_actuator_params.json`](../benchmarks/v3_gallery/10_acausal_fmi_actuator/fmi3_actuator_params.json).
- **Invent:** Coupled Electrical + Rotational + Thermal actuator using unit-checked conservation connectors and temperature-dependent winding resistance.
- **Simulate:** Compile `.epm` with strict SI dimensional checking, execute symbolic alias elimination + sparse CSR Jacobian generation (`compile_dae_scalable`), and run monolithic stiff simulation.
- **Stress:** Export/parse/SHA-256-seal 3-FMU FMI 3.0 XML bundles and compare `ImplicitWaveformRelaxation` co-simulation against monolithic `RadauIia5` reference (`max_err < 1e-5`).
- **Export:** Emit verified FMI 3.0 XML descriptors, SHA-256-sealed bundle manifest, and coupled waveform residual receipts.

---

## Contributing a New Gallery Invention

1. Place real user-format engineering source files under `benchmarks/v3_gallery/<NN>_<slug>/` (LF line endings, UTF-8 without BOM, zero third-party vendor brand names).
2. Recompute and seal exact `sha256` and `size_bytes` entries in `benchmarks/v3_gallery/MANIFEST.json`.
3. Add an independent `#[test]` in `crates/ep-kernel/tests/v3_reference_gallery.rs` that loads strictly from disk and asserts physical invariants (positive checks + fail-closed negative controls where applicable), keeping unoptimized debug runtime fast and CI-safe.
4. Add a matching `Invent -> Simulate -> Stress -> Export` section in this guide and verify `node --test tests/master-plan-integrity.test.mjs` reports zero broken relative links.
