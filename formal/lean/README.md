# Electrophysics Lab — Lean 4 Formal Verification (`Track 7` / `TODO V3-095`)

Zero-`Mathlib`, zero-`sorry`, zero-custom-axiom machine-checked proofs of core invariants in `ep-kernel`, pinned to **Lean `4.14.0`** (`lean-toolchain`).

## Verified Modules (49 Theorems)

| Module | Rust Kernel Source | Theorems | Axiom Footprint |
| :--- | :--- | :---: | :--- |
| `EpFormal/Admission.lean` | `ep-core/src/admission.rs`, `ep-quantum/src/admission.rs` | 11 | `propext`, `Quot.sound` |
| `EpFormal/CliffordSymplectic.lean` | `ep-quantum/src/qec.rs` (`PauliFrame`) | 10 | **Zero axioms** |
| `EpFormal/QecRepetition.lean` | `ep-quantum/src/qec.rs` (`RepetitionCode`) | 5 | 1 zero-axiom, 4 `propext` |
| `EpFormal/OpcodeDisjoint.lean` | `ep-avr/src/cpu.rs` (ATmega328P decoder) | 3 | `propext`, `Quot.sound` |
| `EpFormal/KirchhoffCharge.lean` | `ep-circuit/src/bsim.rs`, `solver.rs` (KCL & Ward-Dutton) | 5 | `propext`, `Quot.sound` |
| `EpFormal/MultiRadixMargin.lean` | `ep-logic/src/algebra7.rs`, `radix.rs` (R-ary margins) | 4 | `propext`, `Classical.choice`, `Quot.sound` |
| `EpFormal/DaeAliasRank.lean` | `ep-circuit/src/acausal_dae.rs` (alias elim & rank) | 5 | `propext`, `Classical.choice`, `Quot.sound` |
| `EpFormal/WilsonBounds.lean` | `ep-core/src/yield_report.rs` (`wilson_score_95`) | 6 | `propext`, `Quot.sound` |

## Reproduce Locally or in CI

```bash
# Static zero-sorry / zero-axiom / zero-native_decide hygiene check (works without Lean installed)
node scripts/v4-oracles/track7-lean4-audit.mjs --dir formal/lean

# Full fail-closed kernel build + #print axioms audit (enforced in CI by track7-lean4-formal-proofs.yml)
node scripts/v4-oracles/track7-lean4-audit.mjs --dir formal/lean --require-live
```
