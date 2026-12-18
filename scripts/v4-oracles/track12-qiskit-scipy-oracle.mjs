#!/usr/bin/env node
/**
 * Track 12 — Independent Qiskit & SciPy Differential Oracle Harness.
 *
 * Verifies the SHA-256 seal of `track12_quantum_oracle_dump` and delegates numerical
 * cross-verification to `scripts/v4-oracles/track12-qiskit-scipy-oracle.py`.
 *
 * Usage:
 *   node scripts/v4-oracles/track12-qiskit-scipy-oracle.mjs --dump <path> [--require-live]
 */

import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import path, { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const PY_ORACLE = join(here, 'track12-qiskit-scipy-oracle.py');

export function sha256Hex(text) {
  return createHash('sha256').update(text, 'utf8').digest('hex');
}

export function verifyTrack12DumpIntegrity(envelope) {
  const errors = [];
  if (!envelope || envelope.schema !== 'track12-qiskit-scipy-oracle-v1') {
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
  for (const key of [
    'transmonProfile',
    'nThermalPhotons',
    'qutritDrag',
    'twoTransmonCz',
    'dispersiveReadoutIq',
    'kickmixUnitary6q',
    'kickmixGidneyHmr3q',
  ]) {
    if (!(key in payload)) errors.push(`missing required section: ${key}`);
  }
  return { ok: errors.length === 0, errors, payload };
}

function findPythonWithQiskitScipy() {
  const candidates = process.platform === 'win32' ? ['python', 'python3'] : ['python3', 'python'];
  for (const cmd of candidates) {
    try {
      execFileSync(cmd, ['-c', 'import qiskit, scipy, numpy'], { stdio: 'ignore' });
      return cmd;
    } catch {
      // try next candidate
    }
  }
  return null;
}

export function runTrack12Oracle(dumpPath, requireLive = false) {
  const raw = readFileSync(dumpPath, 'utf8');
  const envelope = JSON.parse(raw);
  const check = verifyTrack12DumpIntegrity(envelope);
  if (!check.ok) {
    throw new Error(`Track 12 dump integrity failed: ${check.errors.join('; ')}`);
  }

  const pyCmd = findPythonWithQiskitScipy();
  if (!pyCmd) {
    if (requireLive) {
      throw new Error('Python with qiskit + scipy + numpy not found (--require-live)');
    }
    console.log('TRACK12-QISKIT-SCIPY-ORACLE-SKIP: Python/Qiskit/SciPy not installed locally.');
    return;
  }

  const out = execFileSync(pyCmd, [PY_ORACLE, dumpPath], { encoding: 'utf8' });
  process.stdout.write(out);
  if (!out.includes('TRACK12-QISKIT-SCIPY-ORACLE-PASS')) {
    throw new Error('Python oracle did not emit TRACK12-QISKIT-SCIPY-ORACLE-PASS');
  }
}

function main() {
  const args = process.argv.slice(2);
  const dumpIdx = args.indexOf('--dump');
  if (dumpIdx < 0 || !args[dumpIdx + 1]) {
    console.error('Usage: track12-qiskit-scipy-oracle.mjs --dump <path> [--require-live]');
    process.exit(2);
  }
  const dumpPath = args[dumpIdx + 1];
  const requireLive = args.includes('--require-live');
  runTrack12Oracle(dumpPath, requireLive);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}