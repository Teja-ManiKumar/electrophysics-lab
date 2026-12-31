#!/usr/bin/env node
/**
 * Track 7 — Fail-Closed Lean 4 Formal Proof & Axiom Auditor.
 *
 * 1. Static hygiene gate (always runs, even without `lake` locally):
 *    - Scans every `.lean` proof file under `formal/lean/EpFormal*`.
 *    - Rejects `sorry`, `admit`, `axiom`, `native_decide`, `unsafe`,
 *      `implemented_by`, and `partial def`.
 * 2. Live kernel verification gate (`--require-live` in CI):
 *    - Executes `lake build` and `lake env lean VerifyAxioms.lean`.
 *    - Verifies all 25 headline theorems print and depend ONLY on Lean's
 *      standard trusted axioms (`propext`, `Classical.choice`, `Quot.sound`) —
 *      explicitly failing closed on `sorryAx`, `Lean.ofReduceBool`,
 *      `Lean.trustCompiler`, or any custom axiom.
 */

import { execFileSync } from 'node:child_process';
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

export const ALLOWED_AXIOMS = new Set(['propext', 'Classical.choice', 'Quot.sound']);
export const MIN_EXPECTED_THEOREMS = 35;

export const EXPECTED_THEOREMS = [
  // Admission (11)
  'EpFormal.Admission.admitQuantumInteractive_iff',
  'EpFormal.Admission.admitOffline_iff',
  'EpFormal.Admission.admitMna_fail_closed',
  'EpFormal.Admission.admitThermalGrid_fail_closed',
  'EpFormal.Admission.admitMonteCarlo_fail_closed',
  'EpFormal.Admission.profileBudgets_monotonic',
  'EpFormal.Admission.admitProfile_mono',
  'EpFormal.Admission.admitProfile_browser_to_desktop_to_signoff',
  'EpFormal.Admission.checkedStatevectorBytes_none_iff',
  'EpFormal.Admission.checkedStatevectorBytes_some_lt_u64',
  'EpFormal.Admission.checkedStatevectorBytes_admit_sound',
  // Clifford Symplectic Algebra (10)
  'EpFormal.CliffordSymplectic.hadamard1_involutive',
  'EpFormal.CliffordSymplectic.phase1_involutive_unsigned_frame',
  'EpFormal.CliffordSymplectic.cnot01_involutive',
  'EpFormal.CliffordSymplectic.cz01_involutive',
  'EpFormal.CliffordSymplectic.cz01_eq_h_cnot_h',
  'EpFormal.CliffordSymplectic.cz01_symmetric',
  'EpFormal.CliffordSymplectic.hadamard1_preserves_symp1',
  'EpFormal.CliffordSymplectic.phase1_preserves_symp1',
  'EpFormal.CliffordSymplectic.cnot01_preserves_symp2',
  'EpFormal.CliffordSymplectic.cz01_preserves_symp2',
  // QEC Repetition Codes (5)
  'EpFormal.QecRepetition.syndromeDecode3_eq_majority3',
  'EpFormal.QecRepetition.decode3_corrects_all_weight_le_1',
  'EpFormal.QecRepetition.decode3_fails_all_weight_ge_2',
  'EpFormal.QecRepetition.decode5_corrects_all_weight_le_2',
  'EpFormal.QecRepetition.decode5_fails_all_weight_ge_3',
  // AVR Opcode Disjointness (3)
  'EpFormal.OpcodeDisjoint.avrCoreRules_count',
  'EpFormal.OpcodeDisjoint.avrCoreRules_all_canonical',
  'EpFormal.OpcodeDisjoint.avrCoreRules_pairwise_disjoint',
  // MNA KCL & Ward-Dutton Charge Conservation (5)
  'EpFormal.KirchhoffCharge.kcl_single_branch_zero',
  'EpFormal.KirchhoffCharge.kcl_global_current_conservation',
  'EpFormal.KirchhoffCharge.ward_dutton_column_sum_zero',
  'EpFormal.KirchhoffCharge.ward_dutton_row_sum_zero',
  'EpFormal.KirchhoffCharge.ward_dutton_row_and_col_sum_zero',
  // Multi-Radix Noise-Margin Positivity (4)
  'EpFormal.MultiRadixMargin.perturbed_output_stays_in_input_band',
  'EpFormal.MultiRadixMargin.separated_bands_input_disjoint',
  'EpFormal.MultiRadixMargin.multi_radix_gap_positive',
  'EpFormal.MultiRadixMargin.multi_radix_no_symbol_aliasing',
  // Pantelides / BLT Alias Elimination Rank Conservation (5)
  'EpFormal.DaeAliasRank.alias_elim_preserves_counts',
  'EpFormal.DaeAliasRank.alias_elim_preserves_squareness',
  'EpFormal.DaeAliasRank.alias_elim_matching_rank_drop_one',
  'EpFormal.DaeAliasRank.alias_elim_lift_matching',
  'EpFormal.DaeAliasRank.alias_elim_preserves_nonsingularity',
  // Exact Wilson Score Confidence-Interval Bounds (6)
  'EpFormal.WilsonBounds.wilson_D_pos',
  'EpFormal.WilsonBounds.wilson_center_in_unit',
  'EpFormal.WilsonBounds.wilson_discriminant_pos',
  'EpFormal.WilsonBounds.wilson_lo_nonneg',
  'EpFormal.WilsonBounds.wilson_hi_le_one',
  'EpFormal.WilsonBounds.wilson_interval_bounds',
];

const FORBIDDEN_PATTERNS = [
  { name: 'sorry', re: /\bsorry\b/ },
  { name: 'admit', re: /\badmit\b/ },
  { name: 'axiom', re: /^\s*axiom\b/m },
  { name: 'native_decide', re: /\bnative_decide\b/ },
  { name: 'unsafe', re: /^\s*unsafe\b/m },
  { name: 'implemented_by', re: /\bimplemented_by\b/ },
  { name: 'partial def', re: /^\s*partial\s+def\b/m },
];

export function stripLeanComments(source) {
  let out = source.replace(/\/-[\s\S]*?-\//g, '');
  out = out.replace(/--[^\n]*/g, '');
  return out;
}

export function auditLeanSourceText(filename, source) {
  const clean = stripLeanComments(source);
  const violations = [];
  for (const pat of FORBIDDEN_PATTERNS) {
    if (pat.re.test(clean)) {
      violations.push(`${filename}: forbidden token '${pat.name}'`);
    }
  }
  return violations;
}

export function parsePrintAxiomsOutput(stdout) {
  const found = new Map();
  const normalized = stdout.replace(/\r?\n/g, '\n');
  for (const noAx of normalized.matchAll(/^'([^']+)' does not depend on any axioms$/gm)) {
    found.set(noAx[1], []);
  }
  for (const withAx of normalized.matchAll(/^'([^']+)' depends on axioms:\s*\[([^\]]*)\]/gm)) {
    const axioms = withAx[2]
      .split(',')
      .map((s) => s.trim())
      .filter(Boolean);
    found.set(withAx[1], axioms);
  }
  return found;
}

export function verifyAxiomMap(axiomMap, expectedTheorems = EXPECTED_THEOREMS) {
  const errors = [];
  for (const thm of expectedTheorems) {
    if (!axiomMap.has(thm)) {
      errors.push(`missing #print axioms output for '${thm}'`);
      continue;
    }
    const used = axiomMap.get(thm);
    for (const ax of used) {
      if (!ALLOWED_AXIOMS.has(ax)) {
        errors.push(`theorem '${thm}' uses disallowed axiom '${ax}'`);
      }
    }
  }
  return { ok: errors.length === 0, errors };
}

function walkLeanFiles(dir) {
  const results = [];
  for (const entry of readdirSync(dir)) {
    if (entry === '.lake' || entry === 'lakefile.lean') continue;
    const full = join(dir, entry);
    const st = statSync(full);
    if (st.isDirectory()) {
      results.push(...walkLeanFiles(full));
    } else if (entry.endsWith('.lean')) {
      results.push(full);
    }
  }
  return results;
}

function detectLake(cwd) {
  try {
    return execFileSync('lake', ['--version'], {
      cwd,
      encoding: 'utf8',
      timeout: 15_000,
      stdio: ['ignore', 'pipe', 'pipe'],
    }).trim();
  } catch {
    return null;
  }
}

export function verifyRustLeanConstantParity(repoRoot) {
  const rustSrc = readFileSync(
    join(repoRoot, 'crates/ep-kernel/ep-core/src/admission.rs'),
    'utf8',
  );
  const leanSrc = readFileSync(
    join(repoRoot, 'formal/lean/EpFormal/Admission.lean'),
    'utf8',
  );
  const names = [
    'QUANTUM_INTERACTIVE_MAX_QUBITS',
    'QUANTUM_STATEVECTOR_BROWSER_MAX_QUBITS',
    'MNA_MAX_NODES',
    'MNA_MAX_VOLTAGE_SOURCES',
    'THERMAL_MAX_COLS',
    'THERMAL_MAX_ROWS',
    'ARENA_MAX_BYTES',
    'MONTE_CARLO_MAX_TRIALS',
    'NATIVE_DESKTOP_QUANTUM_DM_MAX_QUBITS',
    'NATIVE_DESKTOP_QUANTUM_SV_MAX_QUBITS',
    'NATIVE_DESKTOP_MNA_MAX_NODES',
    'NATIVE_DESKTOP_MNA_MAX_VOLTAGE_SOURCES',
    'NATIVE_DESKTOP_THERMAL_MAX_COLS',
    'NATIVE_DESKTOP_THERMAL_MAX_ROWS',
    'NATIVE_DESKTOP_ARENA_MAX_BYTES',
    'NATIVE_DESKTOP_MONTE_CARLO_MAX_TRIALS',
    'NATIVE_SIGNOFF_QUANTUM_DM_MAX_QUBITS',
    'NATIVE_SIGNOFF_QUANTUM_SV_MAX_QUBITS',
    'NATIVE_SIGNOFF_MNA_MAX_NODES',
    'NATIVE_SIGNOFF_MNA_MAX_VOLTAGE_SOURCES',
    'NATIVE_SIGNOFF_THERMAL_MAX_COLS',
    'NATIVE_SIGNOFF_THERMAL_MAX_ROWS',
    'NATIVE_SIGNOFF_ARENA_MAX_BYTES',
    'NATIVE_SIGNOFF_MONTE_CARLO_MAX_TRIALS',
    'MEMORY_SAFETY_NUMERATOR',
    'MEMORY_SAFETY_DENOMINATOR',
  ];
  const parseExpr = (expr) => {
    const cleaned = expr.replace(/_/g, '').trim();
    if (/^\d+$/.test(cleaned)) return BigInt(cleaned);
    const parts = cleaned.split('*').map((p) => p.trim());
    if (parts.length > 1 && parts.every((p) => /^\d+$/.test(p))) {
      return parts.reduce((acc, p) => acc * BigInt(p), 1n);
    }
    throw new Error(`Unsupported constant expression: ${expr}`);
  };
  const mismatches = [];
  for (const name of names) {
    const rm = rustSrc.match(new RegExp(`pub const ${name}:\\s*\\w+\\s*=\\s*([^;]+);`));
    const lm = leanSrc.match(new RegExp(`def ${name}\\s*:\\s*Nat\\s*:=\\s*([^\\n]+)`));
    if (!rm || !lm) {
      mismatches.push(`${name}: missing in ${!rm ? 'Rust' : 'Lean'}`);
      continue;
    }
    const rv = parseExpr(rm[1]);
    const lv = parseExpr(lm[1]);
    if (rv !== lv) {
      mismatches.push(`${name}: Rust=${rv} != Lean=${lv}`);
    }
  }
  return { ok: mismatches.length === 0, checked: names.length, mismatches };
}

export function runTrack7Audit({ leanDir, requireLive = false }) {
  const root = resolve(leanDir);
  const files = walkLeanFiles(root);
  if (files.length < 6) {
    throw new Error(`Expected >= 6 Lean files under ${root}, found ${files.length}`);
  }

  const staticViolations = [];
  for (const f of files) {
    const rel = relative(root, f).replace(/\\/g, '/');
    staticViolations.push(...auditLeanSourceText(rel, readFileSync(f, 'utf8')));
  }
  if (staticViolations.length > 0) {
    throw new Error(`Lean static hygiene failed:\n  - ${staticViolations.join('\n  - ')}`);
  }
  console.log(
    `[LEAN4-STATIC PASS=true] scanned ${files.length} Lean files: 0 sorry, 0 admit, 0 custom axioms, 0 native_decide`,
  );

  const repoRoot = resolve(root, '../..');
  const parity = verifyRustLeanConstantParity(repoRoot);
  if (!parity.ok) {
    throw new Error(`Rust-to-Lean admission constant drift:\n  - ${parity.mismatches.join('\n  - ')}`);
  }
  console.log(`[LEAN4-RUST-PARITY PASS=true] ${parity.checked}/${parity.checked} admission constants match Rust ep-core`);

  if (EXPECTED_THEOREMS.length < MIN_EXPECTED_THEOREMS) {
    throw new Error(
      `Expected >= ${MIN_EXPECTED_THEOREMS} audited theorems, got ${EXPECTED_THEOREMS.length}`,
    );
  }

  const lakeVer = detectLake(root);
  if (!lakeVer) {
    const msg =
      'TRACK7-LEAN4-SKIP: `lake` not on PATH (static zero-sorry/zero-axiom hygiene verified locally).';
    if (requireLive) throw new Error(`FAIL-CLOSED (--require-live): ${msg}`);
    console.log(msg);
    return { skipped: true, passed: false };
  }

  const leanVer = execFileSync('lean', ['--version'], {
    cwd: root,
    encoding: 'utf8',
    timeout: 15_000,
  }).trim();
  console.log(`[LEAN4-ENV] ${leanVer} | ${lakeVer}`);

  execFileSync('lake', ['build'], {
    cwd: root,
    encoding: 'utf8',
    timeout: 180_000,
    stdio: 'inherit',
  });

  const axiomOut = execFileSync('lake', ['env', 'lean', 'VerifyAxioms.lean'], {
    cwd: root,
    encoding: 'utf8',
    timeout: 60_000,
  });

  const axiomMap = parsePrintAxiomsOutput(axiomOut);
  const check = verifyAxiomMap(axiomMap);
  if (!check.ok) {
    throw new Error(`Lean axiom verification failed:\n  - ${check.errors.join('\n  - ')}`);
  }

  let pureZeroAxiomCount = 0;
  for (const thm of EXPECTED_THEOREMS) {
    const axs = axiomMap.get(thm);
    if (axs.length === 0) pureZeroAxiomCount++;
    console.log(`[LEAN4-AXIOM PASS=true] ${thm} -> [${axs.join(', ') || 'ZERO AXIOMS'}]`);
  }

  console.log(
    `TRACK7-LEAN4-FORMAL-PASS: ${EXPECTED_THEOREMS.length}/${EXPECTED_THEOREMS.length} theorems machine-checked (${pureZeroAxiomCount} with ZERO axioms, 0 sorryAx, 0 custom axioms) on ${leanVer}.`,
  );
  return { skipped: false, passed: true, leanVer, pureZeroAxiomCount };
}

function main() {
  const argv = process.argv.slice(2);
  const requireLive = argv.includes('--require-live');
  const dIdx = argv.indexOf('--dir');
  const leanDir = dIdx >= 0 && dIdx + 1 < argv.length ? argv[dIdx + 1] : 'formal/lean';
  runTrack7Audit({ leanDir, requireLive });
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  main();
}