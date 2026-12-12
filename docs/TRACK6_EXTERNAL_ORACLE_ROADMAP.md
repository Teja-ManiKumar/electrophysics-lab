# Electrophysics Lab - Track 6 Live External-Tool Differential Oracle Roadmap

**Core Principle:** Every pure-Rust solver and exporter inside `ep-kernel` is audited fail-closed in CI against independent external industry tools and numerical reference implementations (`--require-live`, SHA-256 artifact sealing, and mandatory negative controls that must fail closed).

> **Qualification Boundary:** Passing Track 6 software and external-EDA differential oracles proves mathematical and format parity against independent tools, **not** physical hardware qualification. Issues `#74` and `#89` remain open for real physical hardware acquisition, calibration, and independent review.

---

## Live Status Summary (Baseline: `fb13b07`, 97/97 CI Workflows Green)

| Track | Domain / Target Crates | External Reference Oracle(s) | CI Workflow | Status | Verified Commit(s) |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Track 6A** | Analog & Nonlinear Circuits (`ep-circuit`) | Live `ngspice` (DC sweep + transient) | `track6a-nonlinear-spice-oracle.yml` | **Complete** | `f768ba0`, `738bfb1` |
| **Track 6B / 6B-Ext** | RTL-to-GDSII Silicon (`ep-chip`, `rtl_to_gds.rs`) | Live KLayout `0.30.14` (DRC + `LayoutToNetlist` LVS) + OpenSTA `2.0.17` (FF/TT/SS comb + seq Setup/Hold) | `track6b-self-generated-silicon-oracle.yml` | **Complete** | `58f3253`, `9a8ad3d`, `dd61435` |
| **Track 6C** | 4-Layer PCB & SI/PI (`ep-pcb`) | Live KiCad `8.0.9` (`kicad-cli` DRC + Gerber/drill export) + independent NumPy `1.26.4` RF/S-param/PDN/ZIP oracle | `track6c-self-generated-pcb-sipi-oracle.yml` | **Complete** | `2073464`, `d0ca6e1`, `244c152` |
| **Track 6D** | ATmega328P MCU & Peripherals (`ep-avr`) | Live `avr-gcc 7.3.0` + `libsimavr 1.6` (real compiled C firmware) | `track6d-live-avr-simavr-oracle.yml` | **Complete** | `565b42f` |
| **Track 6E** | Thermal PDE, Cryo-Quench & Electromechanics (`ep-thermal`, `ep-mech`) | Live Python/SciPy `1.11.4` (`splu`/`expm_multiply`/`solve_ivp(Radau)`) + NumPy `1.26.4` | `track6e-thermal-mech-scipy-oracle.yml` | **Complete** | `3d417aa` |
| **Track 6F** | Quantum Statevector, Noise, QEC & Cryo-Stack (`ep-quantum`) | Live Python/SciPy `1.11.4` (`expm` statevector + 16x16 Lindblad superoperator) + NumPy `1.26.4` | `track6f-quantum-scipy-oracle.yml` | **Complete** | `5f7920a` |
| **Track 6G** | Digital RTL, STA/VCD & Mixed-Signal Boundary (`ep-logic`, `ep-mixed`) | Live Icarus Verilog `12.0` (`iverilog`/`vvp`) + `ngspice-42` (`.tran`/`.op`) | `track6g-logic-mixed-oracle.yml` | **Complete** | `fb13b07` |

---

## Completed Tracks (6A - 6G — All 7 Live Oracles Green)

### Track 6A - Nonlinear SPICE Circuit Oracle (`ep-circuit`)
- [x] Source-stepping / Gmin continuation and TR-BDF2 breakpoint handling in `ep-circuit`
- [x] Self-generated SPICE dump (`crates/ep-kernel/examples/nonlinear_spice_oracle_dump.rs`)
- [x] Live `ngspice` differential DC & transient verification (`track6a-nonlinear-spice-oracle.yml`)
- [x] Fail-closed negative controls and strict Rust `1.100` Clippy compatibility (`738bfb1`)

### Track 6B & 6B-Ext - Self-Generated Silicon Oracle (`ep-chip` + `rtl_to_gds.rs`)
- [x] Mapped structural Verilog exporter + SKY130 standard-cell GDSII/SPICE generator (`58f3253`)
- [x] Live KLayout `0.30.14` C++ engine (`klayout.db`) geometric DRC + full `LayoutToNetlist` / `NetlistComparer` MOS3 LVS (`dd06e63`, `4af419e`, `326115d`, `dd61435`)
- [x] Live OpenSTA `2.0.17` 3-corner (FF/TT/SS) combinational and sequential `dfxtp_1` Setup/Hold timing audit (`9a8ad3d`)
- [x] Fail-closed DRC/LVS/timing negative controls in `track6b-self-generated-silicon-oracle.yml`

### Track 6C - Self-Generated 4-Layer PCB & SI/PI Oracle (`ep-pcb`)
- [x] Strict KiCad 8 S-expression assembly exporter with sorted net IDs (`ep-pcb/src/kicad_io.rs`)
- [x] Live KiCad `8.0.9` (`kicad-cli pcb drc --all-track-errors --severity-all` + production export: 12 Gerbers + 1 Excellon drill)
- [x] Independent NumPy `1.26.4` differential verification:
  - Differential pair `Z_diff` relative error: `0.00e+0`
  - 2-port ABCD -> `S11`/`S21` (25 pts) max error: `1.42e-14 dB` (passivity verified)
  - Multi-decap PDN `|Z(f)|` (33 pts) max relative error: `1.27e-15`
  - JLCPCB `.zip` archive CRC-32 + 9 Gerbers + 1 drill check
- [x] Fail-closed negative controls: copper-short crossing caught by KiCad 8 (`err=3`, `tracks_crossing`), 12 A PDN overload rejected (`Zpk=0.1389 > 0.0138 Ohm`), and SHA-256 tamper detection

### Track 6D - Live `avr-gcc` & `libsimavr` Differential Oracle (`ep-avr`)
- [x] `ep-avr` Intel HEX differential runner (`crates/ep-kernel/examples/avr_oracle_runner.rs`) + C `libsimavr` driver (`scripts/v4-oracles/track6d-simavr-ref.c`)
- [x] Live `avr-gcc 7.3.0 -mmcu=atmega328p -Os` + `avr-objcopy -O ihex` compilation of 3 C firmwares executed identically on `ep-avr` and `libsimavr 1.6`:
  - `avr-alu-crc8-sram`: PROGMEM `LPM`, hardware `MUL`, 16-bit MAC, CRC-8 - exact SRAM/GPIO match & **0-cycle delta** (`2,152` vs `2,152`)
  - `avr-gpio-timer0-pwm`: Hardware `PINB` write-1-to-toggle + Timer0 Fast PWM (`OCR0A=191`, `OCR0B=63`) + 8 overflow ISRs - exact match & **0-cycle delta** (`16,657` vs `16,657`)
  - `avr-usart0-tx-frame`: 9600-8N1 polled USART0 TX (`"EP-AVR:OK\n"`) - exact byte stream & mailbox checksum match
- [x] Fail-closed corrupted Intel HEX checksum rejection & 1-byte divergence unit tests (`tests/track6d-avr-oracle.test.mjs`)

### Track 6E - Thermal PDE, Dilution Cryostat Quench & Electromechanical Oracle (`ep-thermal`, `ep-mech`)
- [x] SHA-256-sealed `crates/ep-kernel/examples/thermal_mech_oracle_dump.rs` covering 2D Dirichlet/convection PDE, 2D insulated Neumann energy conservation, Bluefors XLD400 dilution cryostat quench/BCS collapse, symplectic DC motor, locked-rotor overtemp, heatsink enclosure, and oversized-grid admission (`3d417aa`)
- [x] Independent Python/SciPy `1.11.4` (`splu`, `spsolve`, `expm_multiply`, `solve_ivp(Radau)`) + NumPy `1.26.4` verifier (`scripts/v4-oracles/track6e-thermal-mech-oracle.py` + `.mjs`):
  - `thermal-2d-dirichlet-be`: `spluMaxErr=2.10e-12 K`, `expmContMaxErr=2.98e-05 K` (`Tmax=315.384 K`)
  - `thermal-2d-insulated-be`: `spluMaxErr=1.76e-12 K`, `dE/E=3.29e-14`
  - `cryo-nominal-12mW-bound` / `cryo-quench-0.80W-negctrl`: `1.25e-08 K` / `2.75e-07 K`, exact `0.00e+00` BCS collapse (`T1=24.07 us`)
  - `mech-dc-motor-coupled`: `maxIErr=3.11e-07 A`, `maxWErr=1.48e-04 rad/s`, `dE/E=5.85e-14` (`2408.1 RPM`)
  - `mech-locked-rotor-negctrl`: `279.35 C` (`err=2.90e-05 C`), `MECH_COIL_OVERTEMP` + `MECH_ROTOR_STALLED` + `UNQUALIFIED_NO_GO`
- [x] Fail-closed SHA-256 tamper unit tests (`tests/track6e-thermal-mech-oracle.test.mjs`) and live Ubuntu CI workflow (`.github/workflows/track6e-thermal-mech-scipy-oracle.yml`, run `48941442329`)

### Track 6F - Quantum Statevector, Decoherence, QEC & Cryo-Stack Oracle (`ep-quantum`)
- [x] SHA-256-sealed `crates/ep-kernel/examples/quantum_oracle_dump.rs` covering 4-qubit SWAP-routed MPS circuits, 2-qubit Lindblad open-system evolution, OpenQASM 2.0 Bell/rotation execution, `PauliFrame` Clifford + `RepetitionCode` (`d=3, 5`), 60 dB cryogenic drive-line / IQ mixer / Purcell decoherence, and 4 fail-closed negative controls (`5f7920a`)
- [x] Independent Python/SciPy `1.11.4` (`scipy.linalg.expm` Kronecker statevector + 16x16 vectorized Lindblad superoperator) + NumPy `1.26.4` verifier (`scripts/v4-oracles/track6f-quantum-oracle.py` + `.mjs`):
  - `mps-unitary-4q-swap`: `1-F=6.66e-16`, `probErr=3.33e-16`, `expZErr=4.44e-16`, `bonds=[2,2,2]`
  - `lindblad-2q-zz-t1t2`: `expmFrobErr=4.15e-04`, `blochErr=4.44e-04`, `TrErr=1.00e-13`, `minEig=4.31e-05`
  - `qasm-bell-and-rot1q`: `bellMarginalErr=3.24e-03`, `rot1qBlochErr=2.30e-04`, `bellPurity=0.99288`
  - `qec-clifford+rep-d3-d5`: exact GF(2) symplectic match, `fail(d3)=1/250`, `fail(d5)=0/250`
  - `cryo-60dB+iq+purcell`: `0.00e+00` error on `n_mxc`, `T1_eff=22.69 us`, `T2_eff=19.23 us`, `IRR=29.96 dB`
- [x] Fail-closed SHA-256 tamper unit tests (`tests/track6f-quantum-oracle.test.mjs`) and live Ubuntu CI workflow (`.github/workflows/track6f-quantum-scipy-oracle.yml`, run `48943393049`)


### Track 6G - Live Icarus Verilog & ngspice Mixed-Signal Oracle (`ep-logic`, `ep-mixed`)
- [x] SHA-256-sealed `crates/ep-kernel/examples/logic_mixed_oracle_dump.rs` covering synthesized full adder (8/8 exhaustive), 3-bit synchronous counter (STA `crit=95ps` + clean dynamic timing + VCD), multi-radix Q4 counter/inverter, CMOS 5V DAC-to-RC-to-Schmitt ADC bridge, 3-inverter ring oscillator, bus contention SOA fault, and setup/hold/malformed-RTL negative controls (`fb13b07`)
- [x] Live **Icarus Verilog `12.0` (stable)** (`iverilog`/`vvp`) + **`ngspice-42`** verifier (`scripts/v4-oracles/track6g-logic-mixed-oracle.mjs`):
  - `logic-full-adder-synth`: 8/8 3-way parity (`ep = iverilog_gate = iverilog_rtl`), 8/8 1-gate corruption caught
  - `logic-counter3-synth`: `[1,2,3,4,5,6,7,0,1]` 3-way match (`crit=95ps`, STA met, dynamic clean)
  - `logic-q4-counter-inv`: multi-radix Q4 Verilog-2005 & VCD parity (`iver=[3,2,1,0,3,2,1,0]`)
  - `mixed-dac-rc-adc-bridge`: `maxVErr=0.287 mV`, ADC crossing `123.42 ns` vs `123.41 ns` (`0.011 ns` err)
  - `mixed-cmos-ring-osc`: `215.78 ns` vs `215.86 ns` (`0.038%` err), SHA-256 bit-identical determinism
  - `mixed-bus-contention-soa`: `Vbus=2.5000 V`, `Ihi=100.00 mA` (`0.000 mA` err), `SOA_PIN_OVERCURRENT_FAIL` + contention tripped
- [x] Fail-closed SHA-256 tamper & parser unit tests (`tests/track6g-logic-mixed-oracle.test.mjs`) and live Ubuntu CI workflow (`.github/workflows/track6g-logic-mixed-oracle.yml`, run `48956094297`)