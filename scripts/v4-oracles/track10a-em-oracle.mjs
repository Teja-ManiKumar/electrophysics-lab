#!/usr/bin/env node
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const pyScript = path.join(__dirname, 'track10a-em-scipy-oracle.py');

export function verifyEmOracleDumpSeal(rawText) {
  let dump;
  try {
    dump = JSON.parse(rawText);
  } catch (err) {
    return { ok: false, reason: `Malformed JSON: ${err.message}` };
  }
  if (!dump || dump.schema !== 'ep-em-scipy-oracle/1' || dump.crateName !== 'ep-em') {
    return { ok: false, reason: 'Invalid schema or crateName in ep-em oracle dump' };
  }
  if (typeof dump.payloadJson !== 'string' || typeof dump.payloadSha256 !== 'string') {
    return { ok: false, reason: 'Missing payloadJson or payloadSha256' };
  }
  const actual = createHash('sha256').update(Buffer.from(dump.payloadJson, 'utf8')).digest('hex');
  if (actual !== dump.payloadSha256) {
    return { ok: false, reason: `SHA-256 tamper detected: expected ${dump.payloadSha256}, got ${actual}` };
  }
  let payload;
  try {
    payload = JSON.parse(dump.payloadJson);
  } catch (err) {
    return { ok: false, reason: `Invalid inner payloadJson: ${err.message}` };
  }
  for (const key of ['stratified2d', 'microstrip50ohm', 'diffMicrostrip', 'transmon3d']) {
    if (!payload[key]) {
      return { ok: false, reason: `Missing required oracle section '${key}'` };
    }
  }
  return { ok: true, dump, payload };
}

function resolvePythonWithScipy() {
  for (const cmd of ['python3', 'python']) {
    const probe = spawnSync(cmd, ['-c', 'import numpy, scipy; print(scipy.__version__)'], {
      encoding: 'utf8',
    });
    if (probe.status === 0) return cmd;
  }
  return null;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2);
  const dumpIdx = args.indexOf('--dump');
  const requireLive = args.includes('--require-live');
  if (dumpIdx < 0 || !args[dumpIdx + 1]) {
    console.error('Usage: node scripts/v4-oracles/track10a-em-oracle.mjs --dump <file> [--require-live]');
    process.exit(2);
  }
  const dumpPath = args[dumpIdx + 1];
  const raw = readFileSync(dumpPath, 'utf8');
  const seal = verifyEmOracleDumpSeal(raw);
  if (!seal.ok) {
    console.error(`FAIL-CLOSED SEAL CHECK: ${seal.reason}`);
    process.exit(1);
  }
  const py = resolvePythonWithScipy();
  if (!py) {
    if (requireLive) {
      console.error('FAIL-CLOSED: python3 with numpy+scipy is required under --require-live');
      process.exit(1);
    }
    console.log('TRACK10A-EM-ORACLE-SKIP: numpy/scipy unavailable locally (seal verified; CI enforces --require-live).');
    process.exit(0);
  }
  const run = spawnSync(py, [pyScript, dumpPath], { stdio: 'inherit' });
  process.exit(run.status ?? 1);
}