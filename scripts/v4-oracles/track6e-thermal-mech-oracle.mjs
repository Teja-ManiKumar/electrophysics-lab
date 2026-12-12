#!/usr/bin/env node
/**
 * Track 6E — Thermal PDE, Cryo-Quench & Electromechanical SciPy Differential Oracle Harness.
 *
 * Verifies the SHA-256 seal of `thermal_mech_oracle_dump` and delegates numerical
 * cross-verification to `scripts/v4-oracles/track6e-thermal-mech-oracle.py` (NumPy + SciPy).
 *
 * Usage:
 *   node scripts/v4-oracles/track6e-thermal-mech-oracle.mjs --dump <path> [--require-live]
 */

import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import path, { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const PY_ORACLE = join(here, 'track6e-thermal-mech-oracle.py');

export function sha256Hex(text) {
  return createHash('sha256').update(text, 'utf8').digest('hex');
}

export function verifyTrack6eDumpIntegrity(envelope) {
  const errors = [];
  if (!envelope || envelope.schema !== 'track6e-thermal-mech-oracle-v1') {
    errors.push(`unexpected schema: ${envelope?.schema}`);
    return { ok: false, errors, payload: null };
  }
  if (typeof envelope.payloadJson !== 'string' || typeof envelope.payloadSha256 !== 'string') {
    errors.push('missing payloadJson or payloadSha256');
    return { ok: false, errors, payload: null };
  }
  const actualSha = sha256Hex(envelope.payloadJson);
  if (actualSha !== envelope.payloadSha256) {
    errors.push(`payload SHA-256 mismatch: expected=${envelope.payloadSha256} actual=${actualSha}`);
    return { ok: false, errors, payload: null };
  }
  let payload = null;
  try {
    payload = JSON.parse(envelope.payloadJson);
  } catch (err) {
    errors.push(`payloadJson parse error: ${err.message}`);
    return { ok: false, errors, payload: null };
  }
  const requiredSections = [
    'thermal2dDirichlet',
    'thermal2dInsulated',
    'thermalAdmissionNegctrl',
    'cryoDilution',
    'mechDcMotor',
    'mechLockedRotorNegctrl',
    'mechEnclosure',
  ];
  for (const key of requiredSections) {
    if (!(key in payload)) errors.push(`missing required section: ${key}`);
  }
  return { ok: errors.length === 0, errors, payload };
}

export function detectPythonSciPy() {
  for (const cmd of ['python3', 'python']) {
    try {
      const out = execFileSync(
        cmd,
        ['-c', 'import numpy, scipy; print(f"{numpy.__version__}|{scipy.__version__}")'],
        { encoding: 'utf8', timeout: 10_000, stdio: ['ignore', 'pipe', 'ignore'] },
      ).trim();
      const [numpyVersion, scipyVersion] = out.split('|');
      if (numpyVersion && scipyVersion) {
        return { ready: true, cmd, numpyVersion, scipyVersion };
      }
    } catch {
      // try next python candidate
    }
  }
  return { ready: false, cmd: null, numpyVersion: null, scipyVersion: null };
}

export function runTrack6eOracle({ dumpPath, requireLive = false }) {
  const envelope = JSON.parse(readFileSync(dumpPath, 'utf8'));
  const check = verifyTrack6eDumpIntegrity(envelope);
  if (!check.ok) {
    throw new Error(`Track 6E dump integrity failed:\n  - ${check.errors.join('\n  - ')}`);
  }

  const py = detectPythonSciPy();
  if (!py.ready) {
    const msg = 'TRACK6E-THERMAL-MECH-ORACLE-SKIP: python3+numpy+scipy not available on PATH (dump SHA-256 verified locally).';
    if (requireLive) {
      throw new Error(`FAIL-CLOSED (--require-live): ${msg}`);
    }
    console.log(msg);
    console.error(msg);
    return { skipped: true, passed: false };
  }

  const out = execFileSync(py.cmd, [PY_ORACLE, dumpPath], {
    encoding: 'utf8',
    timeout: 60_000,
  });
  process.stdout.write(out);
  if (!out.includes('TRACK6E-THERMAL-MECH-ORACLE-PASS:')) {
    throw new Error('SciPy oracle did not emit TRACK6E-THERMAL-MECH-ORACLE-PASS');
  }
  return { skipped: false, passed: true, python: py };
}

function main() {
  const argv = process.argv.slice(2);
  const requireLive = argv.includes('--require-live');
  const dIdx = argv.indexOf('--dump');
  const dumpPath = dIdx >= 0 && dIdx + 1 < argv.length ? argv[dIdx + 1] : null;
  if (!dumpPath) {
    console.error('Usage: track6e-thermal-mech-oracle.mjs --dump <path> [--require-live]');
    process.exit(2);
  }
  runTrack6eOracle({ dumpPath, requireLive });
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  main();
}