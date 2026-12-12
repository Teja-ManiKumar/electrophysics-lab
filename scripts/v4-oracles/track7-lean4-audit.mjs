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

export const EXPECTED_THEOREMS = [
  'EpFormal.Admission.admitQuantumInteractive_iff',
  'EpFormal.Admission.admitOffline_iff',
  'EpFormal.Admission.admitMna_fail_closed',
  'EpFormal.Admission.admitThermalGrid_fail_closed',
  'EpFormal.Admission.admitMonteCarlo_fail_closed',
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
  'EpFormal.QecRepetition.syndromeDecode3_eq_majority3',
  'EpFormal.QecRepetition.decode3_corrects_all_weight_le_1',
  'EpFormal.QecRepetition.decode3_fails_all_weight_ge_2',
  'EpFormal.QecRepetition.decode5_corrects_all_weight_le_2',
  'EpFormal.QecRepetition.decode5_fails_all_weight_ge_3',
  'EpFormal.SymplecticEnergy.motor_midpoint_energy_conservation',
  'EpFormal.SymplecticEnergy.locked_rotor_rl_energy_conservation',
  'EpFormal.OpcodeDisjoint.avrCoreRules_count',
  'EpFormal.OpcodeDisjoint.avrCoreRules_all_canonical',
  'EpFormal.OpcodeDisjoint.avrCoreRules_pairwise_disjoint',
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
  for (const rawLine of stdout.split(/\r?\n/)) {
    const line = rawLine.trim();
    const noAx = line.match(/^'([^']+)' does not depend on any axioms$/);
    if (noAx) {
      found.set(noAx[1], []);
      continue;
    }
    const withAx = line.match(/^'([^']+)' depends on axioms:\s*\[([^\]]*)\]$/);
    if (withAx) {
      const axioms = withAx[2]
        .split(',')
        .map((s) => s.trim())
        .filter(Boolean);
      found.set(withAx[1], axioms);
    }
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