# Track 0 Spec — Uncapped Native Architecture, Compute Core & Arbitrary-Input IPC (`V3-001` – `V3-006`)

**Wave:** Wave 1 | **Primary Crates:** `crates/ep-kernel/ep-core/`, `crates/ep-kernel/`, `crates/ep-kernel-wasm/`, `scripts/`, `.github/workflows/`

---

## TODO V3-001 — Remove 10 MiB WASM Hard Failure & Establish Uncapped Native / Telemetry WASM Build `[DONE at 7f33969]`

* **Target Folders/Files:** `scripts/build-kernel-wasm.mjs`, `.github/workflows/v4-rust-kernel.yml`, `docs/ARCHITECTURE.md`, `docs/MASTER_PLAN_V3.md`.
* **Contract Summary:** Hard 10 MiB failure removed; `WebAssembly.validate()` integrity gate + raw/gzip size telemetry enforced; Two-Knob Scaling model (Graphics Quality Tier vs. Compute Admission Profile) documented.

---

## TODO V3-002 — Tiered Execution Profiles & Uncapped Desktop Admission

* **Target Folders/Files:** `crates/ep-kernel/ep-core/src/admission.rs`, `crates/ep-kernel/ep-core/src/lib.rs`, `crates/ep-kernel/src/live.rs`, `apps/electrophysics-3d/src/ui/cad/admissionSurface.mjs`.
* **Governing Math & Resource Model:**
  * Estimate exact peak workspace bytes $M_{\text{est}}$ before allocation for every solver domain:
    * Dense quantum statevector: $M_{\text{sv}} = 16 \cdot 2^{n_q}$ bytes (`Complex<f64>`).
    * Dense density matrix: $M_{\rho} = 16 \cdot 4^{n_q}$ bytes.
    * Sparse MNA LU: $M_{\text{mna}} \approx 16 \cdot (\text{nnz}(A) \cdot \gamma_{\text{fill}} + 4 N)$ bytes with conservative fill factor $\gamma_{\text{fill}}$.
    * 2D/3D PDE/FEM grid: $M_{\text{mesh}} \approx 64 \cdot N_{\text{dof}} \cdot \bar{d}$ bytes ($\bar{d}$ = average stencil degree).
  * Enforce $M_{\text{est}} \le \alpha \cdot M_{\text{budget}}$ ($\alpha = 0.85$ safety margin) per `ExecutionProfile`.
* **Major & Minor Numerical Details:**
  * Define `ExecutionProfile`:
    * `BrowserInteractive`: preserves legacy interactive defaults (`MNA <= 64` interactive / `4_096` batch, `thermal <= 128x128`, `quantum_dm <= 6`, `arena <= 512 MiB`) so browser tabs stay responsive and existing WP-1.2/Lean-4 parity tests remain 100% green.
    * `NativeDesktop`: auto-scaled from host RAM (`MNA <= 100_000`, `thermal <= 2048x2048`, `quantum_sv <= 26`, `quantum_dm <= 12`, `MC <= 1_000_000`, `arena <= 8 GiB` or 50% host RAM).
    * `NativeSignoff`: uncapped node/grid/trial counts bounded strictly by verified available host memory (`arena_max_bytes` configurable up to host physical RAM limit).
  * Backward compatibility: `AdmissionController::new()` MUST remain identical to `BrowserInteractive` so zero existing admission tests regress.
* **Hard Physical & Safety Invariants:**
  * Monotonic budget ordering: `BrowserInteractive <= NativeDesktop <= NativeSignoff` for every dimension.
  * Checked arithmetic (`u64::checked_mul`, `checked_shl`) everywhere so $n_q \ge 60$ never overflows to a false-positive admission.
* **Fail-Closed Negative Controls:**
  * Integer overflow in memory estimation (`n_qubits = 100`) -> `Admitted = false` with machine-readable `OVERFLOW_MEMORY_ESTIMATE`.
  * Zero or NaN/negative budget fields -> rejected on controller construction.
  * Requesting `NativeSignoff` on `wasm32-unknown-unknown` -> refused fail-closed (`PROFILE_UNAVAILABLE_ON_WASM32`).
* **Quantitative Acceptance Oracles:**
  * Unit tests proving `NativeDesktop` admits 20,000-node MNA, 512×512 thermal, and 20-qubit statevector while `BrowserInteractive` refuses >64 interactive MNA nodes and >6 interactive DM qubits identically to v2.
* **Arbitrary-Input UI/CLI/IPC Wiring:**
  * `LiveRequest` accepts optional `executionProfile` field; `ep-kernel-cli` accepts `--profile browser|desktop|signoff` (defaulting to `desktop` on native CLI).

---

## TODO V3-003 — Native Parallel Compute & SIMD Math Core

* **Target Folders/Files:** `crates/ep-kernel/ep-core/src/compute.rs` *(new)*, `crates/ep-kernel/ep-core/src/det_math.rs`, `crates/ep-kernel/ep-core/src/lib.rs`, `Cargo.toml`.
* **Governing Math & Algorithms:**
  * Cache-blocked BLAS-1/2/3 primitives (`axpy`, `dot`, `nrm2`, `spmv_csr`, tiled `gemm` over `f64` and `Complex64` SoA pairs `(re[], im[])`).
  * Deterministic parallel reduction using fixed binary-tree / chunk-indexed reduction order (never non-deterministic floating-point atomic accumulation across threads).
* **Major & Minor Numerical Details:**
  * Dual-target design: on `wasm32`, executes single-threaded deterministic loops; on native targets, enables scoped worker-pool parallelism (`std::thread::scope` zero-dep or audited thread pool) with explicit `num_threads` configuration and `num_threads = 1` bit-identical parity.
  * Kahan/Neumaier compensated summation for inner products and residual norms where cancellation occurs.
  * Zero `unsafe` in core public API; any platform SIMD intrinsics isolated behind audited `#[cfg(all(not(target_arch = "wasm32"), feature = "simd"))]` feature gates with scalar fallback tested against identical outputs.
* **Hard Physical & Numerical Invariants:**
  * **Bit-identical determinism:** `parallel_dot(a, b, threads=8).to_bits() == parallel_dot(a, b, threads=1).to_bits()` and `spmv_csr` matches naive double-loop within `<= 1e-14` relative error.
  * Finite-value guard: `is_all_finite` verification helpers catch `NaN`/`Inf` before propagation.
* **Fail-Closed Negative Controls:**
  * Dimension mismatch in `axpy`/`dot`/`spmv_csr`/`gemm` returns explicit `ComputeError::DimensionMismatch`, never panicking.
  * Invalid CSR `row_ptr` (non-monotone or out-of-bounds `col_idx`) returns `ComputeError::MalformedSparseMatrix`.
* **Quantitative Acceptance Oracles:**
  * Benchmark tests verifying `spmv_csr` on a 50,000-row 2D/3D Poisson matrix and 4×4–128×128 tiled complex `gemm` match reference naive sums to `< 1e-13` relative error and show positive native multi-thread speedup.
* **Arbitrary-Input UI/CLI/IPC Wiring:**
  * Exposed as shared `ep_core::compute` runtime used by `ep-circuit`, `ep-em`, `ep-thermal`, and `ep-quantum`; `ep-kernel-cli` accepts `--threads <N>`.

---

## TODO V3-004 — Eliminate All 11 Preset-Only V2 IPC Endpoints

* **Target Folders/Files:** `crates/ep-kernel/src/live.rs`, `crates/ep-kernel/src/fmi_cosim.rs`, `apps/electrophysics-3d/src/desktop/contracts.ts`, `crates/ep-kernel/tests/`.
* **Governing Architecture Contract:**
  * Every one of the 11 V2 `LivePayload` variants MUST accept an optional arbitrary user-authored specification struct alongside its backward-compatible `preset: Option<String>` field:
    1. `RtlCompile`: accepts raw `verilogSource: Option<String>`, `topModule`, `clockPeriodPs`, `sdcConstraints`.
    2. `AccelPipeline`: accepts custom `AcceleratorSpec` (PE grid dimensions, warp width, SRAM size, workload program).
    3. `BusFabricDebug`: accepts custom `SocFabricSpec` (masters, slaves, address map, ELF/machine words, debugger commands).
    4. `PnsRoute`: accepts custom `PcbBoardSpec` (board outline, layers, nets, obstacles, track widths/clearances, route requests).
    5. `DrcConstraints`: accepts custom `PcbBoardSpec` + custom `DrcConstraintRuleSet` (clearances, diff-pair rules, skew/length budgets).
    6. `QuantumTranspile`: accepts raw `qasmSource: Option<String>`, custom `CouplingGraph`, custom `NativeGateSet`, `optimizationLevel`.
    7. `QuantumTrajectory`: accepts raw `qasmSource` or custom gate sequence + custom `NoiseChannelSpec` + `shots` + `seed`.
    8. `QecDemDecode`: accepts raw `circuitText` / `demText` + `detectorEvents` (or `shots` + `seed`) + decoder options.
    9. `QuantumCalibrationFt`: accepts custom `XebExperimentInput` / `ReadoutCalibrationInput` / `FtWorkloadSpec` + `HardwareNoiseProfile`.
    10. `AcausalDaeCompile`: accepts full `AcausalSystemSpec` (parameters, variables, initial guesses, conservation nodes, raw equations) + `AcausalSimOptions`.
    11. `FmiCoSim`: accepts raw `modelDescriptionXml` for import/validation OR custom `AcausalSystemSpec` for FMI 2.0 export/co-sim stepping.
* **Major & Minor Numerical Details:**
  * Strict serde deserialization: if both `preset` and custom payload are omitted, fail closed cleanly (or default only when explicitly requested). Custom payload takes precedence over `preset` when supplied.
  * All TypeScript contracts in `apps/electrophysics-3d/src/desktop/contracts.ts` mirror exact Rust field names (`camelCase`).
* **Hard Invariants:**
  * Zero breaking changes to existing V2 IPC tests (`v2_*_ipc.rs` and `run-wasm-tests.mjs` all pass unchanged).
* **Fail-Closed Negative Controls:**
  * Malformed user Verilog, non-square acausal DAE, invalid `.dem` syntax, negative clearance, or out-of-bounds qubit index returns `admitted: false` with actionable line/field diagnostics.
* **Quantitative Acceptance Oracles:**
  * 11 new arbitrary-input IPC integration tests (one per variant, using novel non-preset user inputs) + 11 adversarial malformed-input refusal tests passing on both native Rust and compiled WASM.
* **Arbitrary-Input UI/CLI/IPC Wiring:**
  * Full JSON schema exposed over `dispatch_json` (native Tauri IPC, WASM worker, and `ep-kernel-cli`).

---

## TODO V3-005 — Streaming Binary Telemetry & Cancelable Long-Running Job Protocol

* **Target Folders/Files:** `crates/ep-kernel/src/binary_frame.rs`, `crates/ep-kernel/src/batch_runner.rs`, `crates/ep-kernel/src/live.rs`, `apps/electrophysics-3d/src/desktop/binaryFrame.ts`, `apps/electrophysics-3d/src/workers/kernel.worker.ts`.
* **Governing Protocol & Math:**
  * Extend `EPWF` binary framing with `EpwfChunkHeader { job_id: u64, seq: u32, progress_0_1: f32, residual_norm: f64, flags: u32, payload_sha256: [u8; 32] }`.
  * Cooperative cancellation via atomic `CancelToken` checked at outer Newton, time-step, Monte Carlo trial, and QEC shot boundaries.
  * Deterministic checkpoint serialization (`state_vector` + PRNG state + simulation time + SHA-256 digest) enabling exact pause/resume with zero numerical drift.
* **Hard Invariants:**
  * Resumed run from checkpoint at step $k$ MUST match uninterrupted run bit-for-bit at step $N > k$.
  * Canceled job always emits a valid `status: "canceled"` summary with completed iteration count and partial provenance — never a truncated corrupt frame.
* **Fail-Closed Negative Controls:**
  * Corrupted checkpoint SHA-256 or mismatched protocol version refused immediately before resuming.
* **Quantitative Acceptance Oracles:**
  * Round-trip tests verifying checkpoint/resume bit-equality on transient MNA, Monte Carlo yield, and quantum trajectories, plus verified sub-50 ms cancellation latency.
* **Arbitrary-Input UI/CLI/IPC Wiring:**
  * Live progress bar + Cancel button contract in `kernel.worker.ts` and `--checkpoint <FILE> --resume <FILE>` in `ep-kernel-cli`.

---

## TODO V3-006 — Sovereign Naming & Open-Standards Hygiene Audit

* **Target Folders/Files:** `crates/ep-kernel/`, `apps/electrophysics-3d/src/`, `docs/`, `tests/master-plan-integrity.test.mjs`.
* **Governing Policy:**
  * Audit user-facing UI labels, public API schemas, and V3 specs to ensure 100% first-party Electrophysics Lab naming; retain third-party tool names *only* inside isolated CI differential-oracle harness scripts (`.github/workflows/track6*`, `scripts/oracles/`) where external cross-check binaries are invoked.
* **Fail-Closed Negative Controls:**
  * Automated integrity test in `tests/master-plan-integrity.test.mjs` verifying `docs/MASTER_PLAN_V3.md` and `docs/v3-specs/*.md` contain zero forbidden third-party brand names and zero broken links.
* **Quantitative Acceptance Oracles:**
  * 0 lint/brand violations across all V3 specs and public UI strings; 100% passing integrity suite.