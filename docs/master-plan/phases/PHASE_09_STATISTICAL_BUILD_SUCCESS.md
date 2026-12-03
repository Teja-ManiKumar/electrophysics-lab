# PHASE 09 — Standalone Statistical Build-Success Engine

Start after Phase 08 kernel integration (WP-8.1) and mount the live
dashboard after WP-8.5. Every package obeys [Law 5](../01_BUILDER_RULES.md#law-5--scientific-honesty),
[Law 7](../01_BUILDER_RULES.md#law-7--end-to-end-desktop-visibility) and
[Law 8](../01_BUILDER_RULES.md#law-8--standalone-runtime-and-open-invention-freedom):
all Monte Carlo, multi-corner and failure-rate math runs 100% inside our own
Rust kernel using sealed offline reference distributions—never calling an
external simulator at runtime and never conflating simulated engineering
yield with physical post-fabrication signoff.

## WP-9.1 — Multi-corner and tolerance device vault

**Objective**

Extend the sealed offline device tables and `ep-circuit` BSIM/passive models
from single nominal `tt` (30 °C) evaluation to multi-corner (`TT`, `SS`,
`FF`, `-40..125 °C`) and datasheet component-tolerance distributions inside
the standalone Rust kernel.

**Exact files**

`data/reference-library/02_pdk_silicon_models.json`,
`data/reference-library/MANIFEST.json`,
`crates/ep-kernel/ep-core/src/reference.rs`,
`crates/ep-kernel/ep-circuit/src/bsim.rs`,
`crates/ep-kernel/ep-circuit/src/bsim_tables.rs`,
`crates/ep-kernel/ep-circuit/tests/multicorner_oracle.rs`,
`tests/wp91-multicorner-vault.test.mjs`,
`apps/electrophysics-3d/e2e/wp91-corners.spec.ts`.

**Interface contracts**

Preserve SHA-256 manifest verification via `ep-core`. Every corner and
tolerance distribution cites its exact public PDK or datasheet source and
declares its valid voltage/temperature bounds. Missing or uncharacterized
devices refuse fail-closed rather than inventing parameters.

- [x] Seal multi-corner (`TT`, `SS`, `FF`) and temperature-drift device
  tables plus standard passive tolerance specs (±1%, ±5%, ±10% resistors and
  capacitors, ±5%/±10% supply ripple) in the offline vault.
- [x] Extend `ep-circuit` evaluation to select corner, temperature and
  seeded parameter perturbations deterministically with zero external calls.
- [x] Mount corner and temperature selectors in Silicon CAD inspector with
  live provenance badges.

**Failure modes**

Refuse out-of-envelope temperatures/voltages, tampered SHA-256 vault bytes,
or uncharacterized device families with explicit `INSUFFICIENT_MODEL_DATA`
reasons.

**Hard acceptance gates**

Rust oracles verify multi-corner monotonicity (`FF` > `TT` > `SS` drive
current), temperature drift and offline deterministic repeatability.
Playwright switches corners and temperatures live in Silicon CAD, asserts
solver readout updates and zero external binary calls, and passes native
WebView2 smoke.

## WP-9.2 — Standalone parallel Monte Carlo yield engine

**Objective**

Execute bounded, seeded Monte Carlo variation sweeps (`N >= 1,000` trials)
across process, mismatch, temperature, supply-ripple and passive tolerances
natively in Rust (parallel worker pool on desktop, bounded chunked worker in
WASM).

**Exact files**

`crates/ep-kernel/ep-circuit/src/monte_carlo.rs`,
`crates/ep-kernel/ep-core/src/admission.rs`,
`crates/ep-kernel/src/live.rs`,
`crates/ep-kernel/tests/monte_carlo_oracle.rs`,
`tests/wp92-monte-carlo.test.mjs`,
`apps/electrophysics-3d/e2e/wp92-monte-carlo.spec.ts`.

**Interface contracts**

All Monte Carlo jobs pass `ep-core` memory and trial-count admission before
allocation, accept a fixed seed for byte-identical replay, support clean
cancellation, and stream progress without blocking the 60 FPS render loop.

- [x] Implement deterministic seeded Latin-Hypercube / Gaussian sampling over
  multi-corner BSIM, passive tolerances, temperature and supply ripple.
- [x] Enforce `ep-core` admission caps (trial budget, node budget, arena
  memory <= 512 MB) with honest refusal messages and mid-run cancellation.
- [x] Expose live trial progress, pass/fail histogram and delay/power spread
  through the WP-8.1 native/WASM request bridge.

**Failure modes**

Fail closed on non-finite samples, zero-variance degenerate seeds, unbounded
trial counts, or UI frame-loop stalls.

**Hard acceptance gates**

Rust oracles prove identical seed produces bit-identical survival counts and
quantiles across native and WASM, with nonzero spread under tolerance sweep
and clean refusal above budget. Playwright launches a 1,000-trial sweep,
verifies live progress and cancellation, and passes native WebView2 smoke.

## WP-9.3 — Multi-domain failure aggregator and Wilson CI

**Objective**

Combine every physics failure mechanism—1.95 V SKY130 core SOA overstress,
multi-radix noise-margin collapse, 1085 °C copper fusing, 260 °C FR-4
delamination, 200 °C silicon runaway, timing/setup violation and 12 mW
cryogenic quench—into one mathematically defensible Wilson 95% confidence
yield report.

**Exact files**

`crates/ep-kernel/ep-core/src/yield_report.rs`,
`crates/ep-kernel/ep-thermal/src/lib.rs`,
`crates/ep-kernel/ep-logic/src/radix.rs`,
`crates/ep-kernel/tests/yield_aggregator_oracle.rs`,
`tests/wp93-yield-aggregator.test.mjs`,
`apps/electrophysics-3d/e2e/wp93-yield-breakdown.spec.ts`.

**Interface contracts**

Output a versioned report separating: (1) **Conditional Simulated Build
Success %** with Wilson 95% lower/upper confidence bounds and exact tested
operating envelope, (2) per-failure-mode root-cause counts linked to node
and component IDs, and (3) **Physical Hardware Qualification** which stays
`UNQUALIFIED_NO_GO` unless authenticated physical measurements exist.

- [ ] Aggregate per-trial electrical, noise-margin, thermal and cryogenic
  failure flags across all supported domains without double-counting trials.
- [ ] Compute exact Wilson score 95% confidence intervals and ranked failure
  attribution (e.g., node/component ID, failing corner, margin shortfall).
- [ ] Preserve Law 5 boundaries: return `UNKNOWN` whenever any component in
  the user design lacks calibrated tolerance data.

**Failure modes**

Reject fabricated percentages, hidden uncalibrated components, mismatched
trial denominators, or any attempt to mark simulated yield as physical
fabrication signoff.

**Hard acceptance gates**

Unit and Rust oracles verify exact Wilson 95% interval math, ranked failure
attribution across all six failure modes, and fail-closed `UNKNOWN` on
uncalibrated parts. Playwright inspects a failing custom design, asserts
exact failure attribution and bounds, and passes native WebView2 smoke.

## WP-9.4 — Live Build-Success and risk breakdown dashboard

**Objective**

Mount an interactive Build-Success % and Risk Analysis panel inside the
desktop workbench so users inventing custom circuits, Q4/ternary logic,
SoCs or quantum setups can run stress campaigns, click failing components
in 3D, modify parameters and watch simulated build confidence improve live.

**Exact files**

`apps/electrophysics-3d/src/ui/cad/BuildConfidencePanel.tsx`,
`apps/electrophysics-3d/src/ui/cad/BottomDock.tsx`,
`apps/electrophysics-3d/src/state/experimentBundle.ts`,
`tests/wp94-build-confidence-ui.test.mjs`,
`apps/electrophysics-3d/e2e/wp94-build-confidence.spec.ts`.

**Interface contracts**

Consume only verified WP-9.2/WP-9.3 kernel responses. Clicking any ranked
failure item highlights the offending 3D component/node and lets the user
edit or run Co-Inventor optimization, then re-test and export the sealed
experiment bundle.

- [ ] Mount the Build-Success % gauge (point estimate + Wilson 95% CI +
  operating envelope + provenance badge) and ranked failure-mode table.
- [ ] Wire click-to-highlight from any failure row to its 3D component/node
  and provide one-click re-test after user edits.
- [ ] Export/import full Monte Carlo yield evidence inside sealed
  `.eplab` / experiment bundles.

**Failure modes**

Refuse stale yield results after circuit edits (mark stale immediately until
re-run), reject uncalibrated percentage displays, and prevent dock overflow.

**Hard acceptance gates**

Playwright edits a failing custom circuit (e.g., over-voltage or narrow Q4
margin), observes low Build-Success % with named failure cause, adjusts
design parameters, re-runs the standalone Rust Monte Carlo sweep, confirms
higher verified Build-Success % with updated Wilson bounds and zero console
errors, and passes native WebView2 smoke.
