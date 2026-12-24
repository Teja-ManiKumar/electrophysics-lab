# Track 4 Spec — Production Digital HDL Compiler, Synthesis & Formal Verification (`V3-033` – `V3-040`)

**Wave:** Wave 2 | **Primary Crate:** `crates/ep-kernel/ep-logic/src/`
**Reference Benchmark Domain:** Industrial RTL elaboration, DAG logic synthesis, multi-corner static timing analysis, and SAT/SMT hardware formal verification.

---

## TODO V3-033 — Full IEEE 1364 Verilog-2005 & Synthesizable IEEE 1800 SystemVerilog Frontend

* **Target Folders/Files:** `crates/ep-kernel/ep-logic/src/verilog_io.rs`, `crates/ep-kernel/ep-logic/src/verilog_synth.rs`, `crates/ep-kernel/ep-logic/src/sv_frontend.rs` *(new)*.
* **Governing Language & Elaboration Semantics:**
  * Full preprocessor (`\`define` with macro arguments, `\`ifdef`/`\`elsif`/`\`ifndef`, `\`include` with cycle guard, `\`timescale`).
  * Full synthesizable IEEE 1364-2005 + IEEE 1800 SystemVerilog AST & parameter-elaboration engine:
    * Hierarchical module instantiation with `#(param)` overrides, `localparam`, `genvar`, `generate for` / `generate if` / `generate case` unrolling.
    * `package`, `import`, `typedef`, packed `struct`/`union`, `enum`, multi-dimensional packed/unpacked arrays, `interface` + `modport`.
    * Procedural blocks `always_ff`, `always_comb`, `always_latch`, `always @(posedge/negedge)`, blocking (`=`) vs. non-blocking (`<=`) SSA semantics, `case`/`casez`/`casex`/`unique case`/`priority case`, `function`/`task` inlining, signed/unsigned IEEE bit-width & sign-extension propagation rules.
* **Major & Minor Numerical/Semantic Details:**
  * Exact IEEE 1800 expression bit-width determination (context-determined vs. self-determined operands; `+`, `-`, `*`, `<<`, `<<<`, `>>>`, `?:`, concatenation `{a, b}`, replication `{N{a}}`).
  * Detect unintentional latches in `always_comb` and multiple-driver conflicts across procedural blocks.
* **Hard Invariants:**
  * Parameterized module elaboration produces deterministic canonical net/cell names independent of hash-map order (`BTreeMap` everywhere).
  * Signed right-shift `>>>` preserves sign bit only when operand is signed; mixed signed/unsigned expressions evaluate as unsigned per IEEE 1800 §11.8.1.
* **Fail-Closed Negative Controls:**
  * Circular `\`include`, circular module instantiation, width-truncation hazard diagnostics, inferred latch in `always_comb`, or unsupported non-synthesizable construct (`fork/join`, `#delay` in synthesis mode) returns exact `(file, line, col)` error.
* **Quantitative Acceptance Oracles:**
  * Elaborates multi-file parameterized SystemVerilog cores (pipelined multiplier, FIFO with Gray-code pointers, FSM controller, 32-bit RISC-V core) with zero warnings and exact bit-width parity against compiled reference simulations.
* **Arbitrary-Input UI/CLI/IPC Wiring:**
  * Multi-file HDL project input via `LivePayload::RtlCompile`, Logic Studio HDL editor, and `ep-kernel-cli`.

---

## TODO V3-034 — Word-Level RTL Intermediate Representation & High-Level Optimization Passes

* **Target Folders/Files:** `crates/ep-kernel/ep-logic/src/rtl_ir.rs`, `crates/ep-kernel/ep-logic/src/rtl_opt.rs` *(new)*.
* **Governing IR & Transformation Algebra:**
  * Word-level SSA RTL graph ($V$ = typed bitvector operations `Add`, `Sub`, `Mul`, `Shift`, `Mux`, `Pmux`, `Dff`/`Sdff`/`Adff`, `MemRd`/`MemWr`, `Concat`, `Slice`; $E$ = bit-exact `SigSpec` chunks).
  * Mandatory optimization passes:
    1. Procedural-to-netlist lowering (`proc`): converts decision trees to mux/pmux networks and infers synchronous/asynchronous reset flip-flops (`DFF`, `SDFF`, `ADFF`, `DFFE`).
    2. Constant propagation, dead-wire/dead-cell elimination, bit-level known-constant folding (`opt_expr`).
    3. Structural cell deduplication & common-subexpression sharing (`opt_merge`, `opt_share` across mutually exclusive mux branches).
    4. Mux-tree dead-branch pruning & priority-encoder collapse (`opt_muxtree`).
    5. **FSM Extraction & Recoding:** Identify state registers, transition tables, unreachable states, and one-hot / binary / Gray encoding selection.
    6. **Memory Inference:** Detect synchronous/asynchronous 1R1W/2R1W RAMs and ROMs with write-enable byte masks and map to memory macros or register arrays.
* **Hard Invariants:**
  * Every optimization pass preserves exact cycle-by-cycle I/O equivalence (verified by `TODO V3-039` CEC/BMC on every pass).
* **Fail-Closed Negative Controls:**
  * Conflicting asynchronous set/reset priority or combinational feedback loop without registers flagged explicitly.
* **Quantitative Acceptance Oracles:**
  * Pass pipeline reduces gate area by `>= 25%` on unoptimized behavioral RTL while maintaining 100% formal equivalence.

---

## TODO V3-035 — Industrial AIG/MIG Logic Synthesis & Delay/Area-Driven Technology Mapping

* **Target Folders/Files:** `crates/ep-kernel/ep-logic/src/aig_mapper.rs`, `crates/ep-kernel/ep-logic/src/liberty.rs`, `crates/ep-kernel/ep-logic/src/characterize.rs`.
* **Governing Synthesis Algorithms:**
  * **And-Inverter Graph (AIG) & Majority-Inverter Graph (MIG):** Structural hashing (`strash`), NPN-canonical 4-input equivalence-class rewriting (`rewrite`), window-based MFFC refactoring (`refactor`), algebraic tree balancing (`balance` minimizing logic depth), and sat-sweeping/fraiging for redundant internal equivalences.
  * **Priority-Cut Technology Mapping:** Enumerate $k$-feasible cuts ($k \le 6$) per node, match against arbitrary parsed Liberty `.lib` standard cells (using Boolean NPN signatures for single-output and multi-output cells like `HA`/`FA`/`AOI22`/`OAI21`/`MUX2`), and run iterative area-recovery + timing-driven delay mapping (required-time slack propagation + exact pin-load estimation).
* **Major & Minor Details:**
  * Support full SKY130A `sky130_fd_sc_hd` and GF180MCU standard-cell libraries loaded dynamically from arbitrary user `.lib` files.
  * Exact fanout/slew-aware gate sizing selection during mapping (`_1`, `_2`, `_4` drive strengths).
* **Hard Invariants:**
  * Mapped gate-level netlist is combinatorially and sequentially equivalent to the pre-mapped RTL IR (proven via SAT CEC on every synthesis run).
* **Fail-Closed Negative Controls:**
  * Incomplete `.lib` missing functionally complete basis (e.g., no inverter or NAND/NOR) refused before mapping.
* **Quantitative Acceptance Oracles:**
  * Synthesizes 32-bit Kogge-Stone/ripple ALU, AES S-box, and UART controller onto standard-cell `.lib` achieving `<= 15%` area/depth overhead compared against reference synthesis benchmarks with 100% CEC proof.

---

## TODO V3-036 — Multi-Radix & Custom-Algebra Logic Synthesis Engine

* **Target Folders/Files:** `crates/ep-kernel/ep-logic/src/radix.rs`, `crates/ep-kernel/ep-logic/src/radix_synth.rs`, `crates/ep-kernel/ep-logic/src/custom_algebra.rs`, `crates/ep-kernel/ep-logic/src/algebra7.rs`.
* **Governing Multi-Valued Algebra:**
  * Support arbitrary radix $R \in \{2, 3, 4, \dots, 16\}$ (balanced/unbalanced ternary, quaternary Q4, custom user-defined truth tables & operator algebras).
  * Generalized Post-algebra / MVL prime-implicant minimization (multi-valued Quine-McCluskey + heuristic cover) and ROMDD/MDD canonical decision-diagram equivalence checking.
  * Physical voltage-level mapping: map radix-$R$ symbols to multi-threshold CMOS / pass-transistor / current-mode cells with explicit noise-margin calculation:
    $$NM_k = \min\!\left(V_{IH,k} - V_{OH,k-1},\; V_{OL,k} - V_{IL,k}\right), \quad k \in \{1, \dots, R-1\}$$
* **Hard Physical Invariants:**
  * If any inter-level noise margin $NM_k \le 0$ across PVT corners, fail closed with `MULTI_RADIX_MARGIN_COLLAPSE` rather than claiming valid logic switching.
* **Quantitative Acceptance Oracles:**
  * Synthesizes custom ternary full-adder and quaternary Q4 4-trit/4-quat ALU, verifies 100% ROMDD equivalence, and verifies transistor-level MNA voltage margins match logic thresholds.

---

## TODO V3-037 — Compiled High-Speed 4-State/7-State Event & Cycle HDL Simulator

* **Target Folders/Files:** `crates/ep-kernel/ep-logic/src/engine.rs`, `crates/ep-kernel/ep-logic/src/queue.rs`, `crates/ep-kernel/ep-logic/src/value.rs`, `crates/ep-kernel/ep-logic/src/compiled_sim.rs` *(new)*.
* **Governing Simulation Semantics:**
  * Levelized compiled-code evaluator for synchronous cycle-accurate regions + timing-wheel (`u64` picosecond) discrete-event engine for asynchronous/gate-level paths.
  * IEEE 4-state (`0`, `1`, `X`, `Z`) bit-sliced word packing (`(val: u64, unk: u64)`) and 7-state drive-strength resolution (`Strong0/1`, `Weak0/1`, `HighZ`, `Unknown`, `Contention`).
  * Full IEEE 1497 **SDF** (Standard Delay Format) back-annotation for post-route IOPATH cell delays, INTERCONNECT wire delays, and `$setup`/`$hold`/`$recovery`/`$removal` timing-check assertions.
  * Streaming VCD and compressed FST waveform dump.
* **Hard Invariants:**
  * Zero delta-cycle starvation (deterministic stratified IEEE event queue: active -> inactive -> NBA -> monitor).
  * Contention between opposing strong drivers on a shared tri-state bus always resolves to `X` and emits a contention warning.
* **Quantitative Acceptance Oracles:**
  * `>= 500k` gate-evaluations/sec on native desktop; exact bit-for-bit VCD match against reference behavioral & post-route SDF-annotated gate-level testbenches.

---

## TODO V3-038 — Multi-Corner Multi-Mode Static Timing Analysis Engine

* **Target Folders/Files:** `crates/ep-kernel/ep-logic/src/timing.rs`, `crates/ep-kernel/ep-logic/src/liberty.rs`, `crates/ep-kernel/ep-logic/src/asic_signoff.rs`.
* **Governing Timing Physics & Graph Algorithms:**
  * **Cell Delay & Output Slew:** Bilinear interpolation/extrapolation on Liberty 2D NLDM lookup tables $d(s_{\text{in}}, C_{\text{eff}})$ plus **CCS (Composite Current Source)** waveform receiver-capacitance ($C_1, C_2$) effective-capacitance iteration for resistive interconnect shielding.
  * **Interconnect Delay from IEEE 1481 `.spef`:** Compute exact RC tree moments $m_1$ (Elmore), $m_2$, $m_3$ via path-tracing and apply **D2M / Arnoldi PRIMA reduced-order model** for wire delay and output slew degradation.
  * **Graph-Based & Path-Based STA:** Forward arrival time ($AT_{\text{late/early}}$) and backward required time ($RT_{\text{late/early}}$) over full timing graph with full **SDC** parser (`create_clock`, `create_generated_clock`, `set_input_delay`, `set_output_delay`, `set_false_path`, `set_multicycle_path`, `set_clock_uncertainty`, `set_clock_groups`), **CRPR** (Clock Reconvergence Pessimism Removal), and OCV/AOCV derating across `SS/TT/FF` corners.
  * **CDC Structural Analysis:** Detect unsynchronized clock-domain crossings, multi-bit gray-code gaps, and reset-domain crossings.
* **Hard Invariants:**
  * Setup slack $S_{\text{setup}} = RT_{\text{late}} - AT_{\text{late}} = T_{\text{clk}} + t_{\text{capture}} - t_{\text{launch}} - t_{\text{setup}} - t_{\text{uncert}} - d_{\text{data}} + \text{CRPR}$.
  * Hold slack $S_{\text{hold}} = AT_{\text{early}} - RT_{\text{early}} = t_{\text{launch}} + d_{\text{data,min}} - t_{\text{capture}} - t_{\text{hold}} - t_{\text{uncert}} + \text{CRPR}$.
* **Quantitative Acceptance Oracles:**
  * Matches independent reference STA WNS/TNS/critical-path arrival times on post-route SPEF+SDC circuits within `< 1.5%` (or `< 5 ps`).

---

## TODO V3-039 — Native CDCL SAT & SMT-LIB2/BTOR2 Formal Verification Engine

* **Target Folders/Files:** `crates/ep-kernel/ep-logic/src/sat_cdcl.rs` *(new)*, `crates/ep-kernel/ep-logic/src/equivalence.rs`, `crates/ep-kernel/ep-logic/src/formal_bmc.rs` *(new)*.
* **Governing Formal Algorithms:**
  * **Clean-Room CDCL SAT Solver:** Tseitin CNF encoding from AIG, two-watched-literals BCP unit propagation, First-UIP conflict clause learning with recursive clause minimization, EVSIDS branching heuristic, Luby/glucose restarts, and optional DRAT proof-trace logging.
  * **Combinational Equivalence Checking (CEC):** Miter circuit construction (`ref_out XOR impl_out`) with structural hashing, random simulation filtering, and incremental CDCL proof (returns `PROVEN_EQUIVALENT` or exact distinguishing input vector).
  * **Sequential Formal Verification:** Frame unrolling for Bounded Model Checking (BMC) up to depth $k$, $k$-induction with invariant strengthening, and native **SMT-LIB2** (`QF_BV`) + **BTOR2** exporter/parser.
* **Hard Invariants:**
  * Every `SAT` counterexample is independently re-simulated through the original RTL/AIG to assert the property truly fails (`zero false counterexamples`).
  * Every `UNSAT` proof on small/medium instances optionally validates via internal DRAT checker.
* **Fail-Closed Negative Controls:**
  * Conflict/time budget exhaustion returns explicit `UNKNOWN_BUDGET_EXHAUSTED`, never falsely reporting `PROVEN`.
* **Quantitative Acceptance Oracles:**
  * Proves equivalence of ripple-carry vs. Kogge-Stone 16-bit adders, catches single-gate injected bugs in an 8-bit ALU/AES S-box with exact counterexample waveforms, and verifies FIFO no-overflow/no-underflow assertions via $k$-induction.

---

## TODO V3-040 — Real Multi-Thousand-Gate Open-RTL Regression Suite

* **Target Folders/Files:** `crates/ep-kernel/ep-logic/tests/v3_rtl_regression.rs` *(new)*, `benchmarks/v3_rtl/` *(new)*.
* **Governing Verification Scope:**
  * Continuously exercise the full Track 4 pipeline (SV/Verilog parse -> RTL IR -> AIG/MIG synth -> Liberty mapping -> compiled sim -> multi-corner STA -> CDCL CEC) on real multi-thousand-gate open hardware cores: serial-parallel multiplier, pipelined divider, block cipher (AES/XTEA), UART/SPI/USB-CDC controller, and full 32-bit RISC-V core.
* **Quantitative Acceptance Oracles:**
  * 100% pass rate on all regression cores: clean elaboration, 100% post-synthesis CEC equivalence, finite positive-frequency STA signoff, and zero memory/stack overflows.