# Track 6 Spec — Silicon-Proven Compute Architectures, SoC Fabric & Verification (`V3-050` – `V3-057`)

**Wave:** Wave 3 | **Primary Crates:** `crates/ep-kernel/ep-chip/src/`, `crates/ep-kernel/ep-avr/src/`, `crates/ep-kernel/src/bin/ep-gdb-stub.rs`
**Reference Benchmark Domain:** Composable RISC-V SoC builders, formal/lockstep CPU verification, SIMT GPU microarchitecture, and cycle-accurate MCU ecosystems.

---

## TODO V3-050 — Composable SoC Interconnect Fabric & Automated CSR/Memory-Map Generator

* **Target Folders/Files:** `crates/ep-kernel/ep-chip/src/bus_fabric.rs`, `crates/ep-kernel/ep-chip/src/soc_composer.rs`, `crates/ep-kernel/ep-chip/src/soc.rs`.
* **Governing Architecture & Protocol Rules:**
  * Declarative SoC topology graph connecting arbitrary masters (CPUs, GPU/TPU DMAs, debug bridge) and slaves (SRAM, Flash/XIP, DRAM controller, MMIO peripherals) over:
    * **Wishbone B4** (pipelined/classic `CYC`/`STB`/`WE`/`ACK`/`ERR`/`STALL`).
    * **AXI4 / AXI4-Lite** (5 independent valid/ready channels `AW/W/B/AR/R`, burst types `FIXED/INCR/WRAP`, out-of-order ID tags, atomic exclusivity).
    * **2D Mesh / Ring NoC** with wormhole XY routing, virtual-channel credit flow control, and deadlock-freedom verification.
  * **Automated CSR Bank & Memory-Map Compiler:** Generates non-overlapping base addresses, read/write/W1C register decode logic, C header (`soc_regs.h`), SVD/JSON register map, and synthesizable Verilog interconnect wrappers.
* **Hard Invariants:**
  * Zero address-range overlaps, zero unmapped-hole silent hangs (returns explicit bus `ERR`/`DECERR` exception), and deadlock-free valid/ready handshake rules (no combinational `ready -> valid` loops).
* **Quantitative Acceptance Oracles:**
  * Multi-master contention stress test (CPU + DMA + accelerator hammering shared SRAM/MMIO simultaneously) verifies exact byte-level memory coherence and zero lost transactions.

---

## TODO V3-051 — Linux/RTOS-Capable RV32IMAC & RV64GC Processor Core with MMU & Caches

* **Target Folders/Files:** `crates/ep-kernel/ep-chip/src/cpu.rs`, `crates/ep-kernel/ep-chip/src/isa.rs`, `crates/ep-kernel/ep-chip/src/rvfi_pmp.rs`, `crates/ep-kernel/ep-chip/src/mmu_cache.rs` *(new)*, `crates/ep-kernel/ep-chip/src/elf_debugger.rs`, `crates/ep-kernel/ep-chip/src/gdb_rsp.rs`.
* **Governing ISA & Microarchitecture:**
  * Full unprivileged & privileged RISC-V specification: `RV32IMAC_Zicsr_Zifencei` and `RV64IMAFDC` (IEEE-754 single/double FPU with exact rounding modes & `fflags`, `A` atomics `LR/SC` + `AMO*`, `C` 16-bit compressed instructions).
  * Full M/S/U privilege modes, `mtvec`/`stvec` trap delegation, PMP (Physical Memory Protection) NAPOT/TOR/NA4 regions, **Sv32 / Sv39 MMU** (multi-level hardware page-table walker, ASID-tagged ITLB/DTLB, `SFENCE.VMA`, page-fault/access-fault exceptions).
  * Set-associative L1 I-cache / D-cache + shared L2 cache with MESI/MSI coherence protocol, branch predictor (BTB + Gshare), CLINT (`mtime`/`mtimecmp`/MSIP), and PLIC external interrupt prioritization.
  * Full ELF32/ELF64 loader + DWARF v4/v5 line/symbol resolver + remote RSP debugger stub (`ep-gdb-stub`).
* **Hard Invariants:**
  * Exact RISC-V trap priority order (breakpoint -> instruction access/page fault -> illegal instruction -> misaligned/load-store page fault); `x0` hardwired to 0; strict IEEE-754 NaN-boxing for single-precision floats in RV64FD.
* **Quantitative Acceptance Oracles:**
  * Passes full official RISC-V architectural instruction/privilege/MMU/PMP/atomic/FPU test suites and boots a real compiled bare-metal / RTOS kernel ELF printing over simulated UART with virtual memory enabled.

---

## TODO V3-052 — Synthesizable HDL Generator for Custom-Invented ISAs & Accelerators

* **Target Folders/Files:** `crates/ep-kernel/ep-chip/src/custom.rs`, `crates/ep-kernel/ep-chip/src/custom_arch.rs`, `crates/ep-kernel/ep-chip/src/hdl_emit.rs` *(new)*.
* **Governing Compilation Contract:**
  * Compile user-defined custom instructions (opcode/funct3/funct7 encoding, operand types, micro-op semantics), custom pipeline stages, and custom systolic/vector accelerator datapaths directly into clean, lint-clean synthesizable **IEEE 1364 Verilog-2005 / SystemVerilog**.
  * Feed emitted RTL straight into Track 4 (`ep-logic` synthesis/STA/CEC) and Track 5 (`ep-chip` physical P&R/GDSII) to compute real area, critical-path $f_{\max}$, and power—not synthetic estimates.
* **Hard Invariants:**
  * Emitted RTL passes Track 4 synthesis + cycle-accurate simulation matching the high-level behavioral ISA model on 100% of retired instructions.
* **Fail-Closed Negative Controls:**
  * Overlapping custom opcode bit-patterns or unresolvable pipeline hazard refused before HDL emission.
* **Quantitative Acceptance Oracles:**
  * User-invented custom MAC/CRC/bit-permute instruction compiles to Verilog -> synthesizes to standard cells -> runs in Track 4 simulator matching architectural golden trace 100%.

---

## TODO V3-053 — Cycle-Accurate SIMT GPU & Tensor-Matrix Microarchitecture Engine

* **Target Folders/Files:** `crates/ep-kernel/ep-chip/src/gpu.rs`, `crates/ep-kernel/ep-chip/src/gpu_pipeline.rs`, `crates/ep-kernel/ep-chip/src/tpu.rs`, `crates/ep-kernel/ep-chip/src/tpu_decoupled.rs`.
* **Governing Compute Architecture:**
  * **SIMT GPU Core:** Multi-warp round-robin/GTO scheduler, IPDOM (Immediate Post-Dominator) hardware divergence/reconvergence stack, warp-wide memory coalescing unit (MSHR + cache-line merging), banked shared local memory with exact $N$-way bank-conflict cycle penalties, barrier synchronization unit, and IEEE FP16/BF16/FP32/INT8 arithmetic.
  * **Systolic / Warp-Group Tensor Unit:** Cycle-accurate weight-stationary & output-stationary tiled matrix-multiply-accumulate (`M×N×K`) engine with double-buffered scratchpad DMA, asynchronous warp-group commit barriers, and exact numerical rounding fidelity.
  * **Roofline & Timeline Telemetry:** Compute operational intensity (FLOPs/byte), achieved vs. ridge-point bandwidth/compute ceiling, stall-reason breakdown, and trace-event timeline export.
* **Hard Invariants:**
  * Bit-exact FP32/INT8 GEMM and SIMT divergent-branch kernel outputs matching scalar CPU reference; cycle counts strictly monotone with bank conflicts and cache misses.
* **Quantitative Acceptance Oracles:**
  * Runs arbitrary user SIMT/matrix kernels (vector-add, divergent reduction, tiled GEMM, 2D convolution) with verified exact outputs and roofline bottleneck attribution.

---

## TODO V3-054 — Lockstep Architectural Verification, RVFI Monitor & Functional Coverage Suite

* **Target Folders/Files:** `crates/ep-kernel/ep-chip/src/rvfi_pmp.rs`, `crates/ep-kernel/ep-chip/src/lockstep_dv.rs` *(new)*.
* **Governing Verification Architecture:**
  * Independent golden architectural ISA interpreter running in **instruction-by-instruction lockstep** against the pipelined/RTL core via standard **RVFI** retirement packets (`valid, order, insn, trap, pc_rdata, pc_wdata, rs1/rs2, rd_addr/rd_wdata, mem_addr/rmask/wmask/rdata/wdata`).
  * Seeded **constrained-random instruction stream generator** covering back-to-back hazards, misaligned traps, nested interrupts, PMP boundary crossings, page-table walks, and cache-line evictions.
  * Machine-checked **functional coverage model** tracking instruction opcode matrix, CSR read/write transitions, PMP match modes, and trap-cause cross-coverage.
* **Hard Invariants:**
  * Any single-bit divergence in `rd_wdata`, `pc_wdata`, `trap`, or memory write immediately halts with minimal failing instruction trace.
* **Quantitative Acceptance Oracles:**
  * `>= 100,000` constrained-random instructions retired in lockstep with `0` mismatches and `>= 95%` defined ISA/trap/PMP functional coverage; catches 100% of injected pipeline/forwarding/PMP mutants.

---

## TODO V3-055 — Expanded Cycle-Accurate Embedded MCU Family & Real Peripheral Fidelity

* **Target Folders/Files:** `crates/ep-kernel/ep-avr/src/`, `crates/ep-kernel/ep-chip/src/peripherals.rs`, `crates/ep-kernel/ep-chip/src/sensors.rs`.
* **Governing Embedded Hardware Semantics:**
  * Harden 8-bit AVR (`ep-avr`) cycle-exact instruction timing, 16-bit timers/input-capture/phase-correct PWM, ADC sample-and-hold + reference MUX, watchdog, EEPROM/Flash, UART/SPI/TWI(I2C), and pin-change interrupts.
  * Add 32-bit embedded RV32/MCU peripheral suite (multi-channel complementary PWM with dead-time insertion, quadrature encoder, DMA scatter-gather, CAN-FD frame controller, 12-bit SAR ADC/DAC, programmable IO state-machine block).
* **Hard Invariants:**
  * Every peripheral register bit matches hardware datasheet reset values and cycle-exact flag-clear semantics; firmware runs directly from real compiled ELF or Intel HEX binaries.
* **Quantitative Acceptance Oracles:**
  * Passes cycle-exact timer PWM duty/frequency, SPI/I2C master-slave loopback, ADC conversion timing, and interrupt-latency benchmarks against compiled C firmware binaries.

---

## TODO V3-056 — FPGA Prototyping Export & Virtual Host-Bridge Logic Analyzer

* **Target Folders/Files:** `crates/ep-kernel/ep-chip/src/fpga_export.rs` *(new)*, `crates/ep-kernel/ep-chip/src/logic_capture.rs`, `crates/ep-kernel/src/fab_export.rs`.
* **Governing Prototyping & Debug Contract:**
  * Generate clean top-level synthesizable FPGA wrapper Verilog, clock-manager/reset-synchronizer templates, pinout & timing constraint files (`.xdc`/`.pcf`/`.sdc`), and a **virtual host-bridge & on-chip logic analyzer** supporting trigger-condition capture, CSR peek/poke, and live VCD export.
* **Hard Invariants:**
  * Emitted wrapper instantiates only valid ports from the user's SoC top module with matching widths and directions (verified via Track 4 HDL elaboration).
* **Quantitative Acceptance Oracles:**
  * Exports an FPGA prototyping bundle for a custom RV32 + UART/SPI SoC, validates wrapper elaboration with 0 errors, and captures triggered internal bus waveforms via the virtual logic analyzer.

---

## TODO V3-057 — Whole-SoC Workload-Driven Dynamic Power, DVFS & Thermal Reliability Co-Sim

* **Target Folders/Files:** `crates/ep-kernel/ep-chip/src/power.rs`, `crates/ep-kernel/ep-chip/src/twin.rs`, `crates/ep-kernel/ep-thermal/src/pde.rs`.
* **Governing Coupled Compute-Power-Thermal Equations:**
  * Compute real per-tile dynamic + leakage power from live execution toggling activity $\alpha_i(t)$:
    $$P_i(t) = \alpha_i(t)\, C_{\text{eff},i}\, V_{DD}(t)^2\, f(t) + I_{\text{leak},i}(V_{DD}, T_i)\, V_{DD}(t), \quad I_{\text{leak}} \propto \exp\!\left(\frac{T_i - T_{\text{ref}}}{T_0}\right)$$
  * Close the **DVFS + Thermal-Runaway Feedback Loop**: tile power maps directly onto the 3D die thermal PDE (`ep-thermal`), temperature feeds back into exponential leakage & carrier mobility ($f_{\max}(V, T)$ derating), and hardware DVFS governor throttles $(V_{DD}, f)$ when $T_j \ge T_{\text{throttle}}$ (or trips thermal shutdown at $T_{\text{crit}}$).
* **Hard Physical Invariants:**
  * Positive electro-thermal leakage feedback converges cleanly under sufficient cooling and trips explicit `THERMAL_RUNAWAY` / `DVFS_THROTTLE` events under blocked cooling.
* **Quantitative Acceptance Oracles:**
  * Running a dense GEMM workload vs. idle loop produces physically consistent junction temperature rise, DVFS frequency step-down, and updated lifetime aging & Build Success % in `PhysicsBuildSuccessReport`.