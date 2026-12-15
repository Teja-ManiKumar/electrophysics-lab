#!/usr/bin/env node
/**
 * Track 10B (#183) — Live ngspice -b Differential Oracle for 1,000+ Node Sparse LU,
 * .SUBCKT PARAMS: + Continuations, and Bank-Coughran Adaptive TR-BDF2 LTE.
 *
 * Usage:
 *   node scripts/v4-oracles/track10b-spice-ngspice-oracle.mjs --dump <path> [--require-live]
 */

import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  NGSPICE_NONLINEAR_OPTIONS,
  artifactRoot,
  buildNonlinearDcDeck,
  findNgspice,
  interpolateSeries,
  parseNgspiceOpOutput,
  parseWrdata,
  stripEndDirective,
  waveformMetrics,
} from './ngspice-nonlinear-differential.mjs';

export const TRACK10B_DUMP_SCHEMA = 'ep-spice-wave10b-ngspice-oracle/1';

export function verifyWave10bDumpSeal(rawText) {
  let env;
  try {
    env = JSON.parse(rawText);
  } catch (err) {
    return { ok: false, reason: `Invalid JSON envelope: ${err.message}` };
  }
  if (!env || env.schema !== TRACK10B_DUMP_SCHEMA || env.crateName !== 'ep-circuit') {
    return { ok: false, reason: `Unexpected schema/crateName: ${env?.schema}/${env?.crateName}` };
  }
  if (typeof env.payloadJson !== 'string' || typeof env.payloadSha256 !== 'string') {
    return { ok: false, reason: 'Missing payloadJson or payloadSha256' };
  }
  const actualSha = createHash('sha256')
    .update(Buffer.from(env.payloadJson, 'utf8'))
    .digest('hex');
  if (actualSha !== env.payloadSha256.toLowerCase()) {
    return {
      ok: false,
      reason: `SHA-256 tamper detected: expected ${env.payloadSha256}, computed ${actualSha}`,
    };
  }
  let payload;
  try {
    payload = JSON.parse(env.payloadJson);
  } catch (err) {
    return { ok: false, reason: `Invalid payloadJson: ${err.message}` };
  }
  if (!Array.isArray(payload.cases) || payload.cases.length < 6) {
    return { ok: false, reason: 'Missing required Wave 10B oracle cases (expected >= 6)' };
  }
  return { ok: true, payload };
}

export function buildAdaptiveRefTranDeck(caseDump, outDataPath) {
  const body = stripEndDirective(caseDump.spiceDeck);
  const dtPrint = Math.min(caseDump.hMaxS * 0.5, caseDump.tStopS / 400);
  const dtMax = Math.min(dtPrint * 0.25, caseDump.tStopS / 1000);
  const vecs = caseDump.probeNodes.map((n) => `v(${n})`).join(' ');
  const safeOut = outDataPath.replace(/\\/g, '/');
  return [
    body,
    NGSPICE_NONLINEAR_OPTIONS,
    '.control',
    'set noaskquit',
    'set numdgt=12',
    'set wr_singlescale',
    `tran ${dtPrint} ${caseDump.tStopS} 0 ${dtMax}`,
    `wrdata ${safeOut} ${vecs}`,
    'quit',
    '.endc',
    '.end',
    '',
  ].join('\n');
}

function runNgspiceDeck(ngspiceBin, deckText, tmpDir, tag) {
  const deckPath = join(tmpDir, `${tag}.cir`);
  writeFileSync(deckPath, deckText, 'utf8');
  return execFileSync(ngspiceBin, ['-b', deckPath], {
    encoding: 'utf8',
    timeout: 60_000,
    maxBuffer: 16 * 1024 * 1024,
  });
}

export function runTrack10bAudit(dumpPath, requireLive = false) {
  const raw = readFileSync(dumpPath, 'utf8');
  const seal = verifyWave10bDumpSeal(raw);
  if (!seal.ok) {
    throw new Error(`Wave 10B dump seal verification failed: ${seal.reason}`);
  }
  const cases = seal.payload.cases;
  const ngspiceBin = findNgspice();
  if (!ngspiceBin) {
    if (requireLive) {
      throw new Error('ngspice is required (--require-live) but not found on PATH');
    }
    console.log(
      `TRACK10B-NGSPICE-SKIP: Seal verified (${cases.length} cases, SHA-256 intact). ngspice not on PATH locally.`,
    );
    return { status: 'skipped', checkedCases: cases.length };
  }

  const tmpDir = mkdtempSync(join(artifactRoot(), 'track10b-ngspice-'));
  let passed = 0;
  try {
    for (const c of cases) {
      if (c.kind === 'dc_batch') {
        const deck = buildNonlinearDcDeck(c);
        const stdout = runNgspiceDeck(ngspiceBin, deck, tmpDir, c.id);
        const ngVals = parseNgspiceOpOutput(stdout, c.probeNodes);
        let maxErr = 0;
        for (const node of c.probeNodes) {
          const epV = c.epCircuit.nodeVoltages[node];
          const ngV = ngVals[node];
          const err = Math.abs(epV - ngV);
          if (err > maxErr) maxErr = err;
          if (!Number.isFinite(err) || err > c.toleranceV) {
            throw new Error(
              `[FAIL] ${c.id} node ${node}: ep=${epV.toFixed(6)}V vs ngspice=${ngV.toFixed(6)}V (err=${err.toExponential(3)} > tol=${c.toleranceV})`,
            );
          }
        }
        console.log(
          `[PASS] ${c.id} (${c.epCircuit.nodeCount} nodes, L+U=${c.epCircuit.homotopy.sparseNnzL + c.epCircuit.homotopy.sparseNnzU}): max_err=${maxErr.toExponential(3)}V (tol=${c.toleranceV}V)`,
        );
        passed += 1;
      } else if (c.kind === 'tran_adaptive') {
        const outPath = join(tmpDir, `${c.id}.dat`);
        const deck = buildAdaptiveRefTranDeck(c, outPath);
        runNgspiceDeck(ngspiceBin, deck, tmpDir, c.id);
        const parsed = parseWrdata(readFileSync(outPath, 'utf8'), c.probeNodes);
        const epTimes = c.epCircuit.timesS;
        for (const node of c.probeNodes) {
          const epVals = c.epCircuit.nodeWaveforms[node];
          const ngInterp = interpolateSeries(parsed.times, parsed.series[node], epTimes);
          const m = waveformMetrics(epVals, ngInterp);
          if (m.rmseV > c.rmseTolV || m.maxAbsV > c.maxAbsTolV) {
            throw new Error(
              `[FAIL] ${c.id} node ${node}: rmse=${m.rmseV.toExponential(3)}V (tol=${c.rmseTolV}), maxAbs=${m.maxAbsV.toExponential(3)}V (tol=${c.maxAbsTolV})`,
            );
          }
          console.log(
            `[PASS] ${c.id} (steps=${c.epCircuit.acceptedSteps}, bp=${c.epCircuit.breakpointsHit}, lteRej=${c.epCircuit.lteRejections}): rmse=${m.rmseV.toExponential(3)}V maxAbs=${m.maxAbsV.toExponential(3)}V`,
          );
        }
        passed += 1;
      } else {
        throw new Error(`Unknown Wave 10B case kind: ${c.kind}`);
      }
    }
  } finally {
    rmSync(tmpDir, { recursive: true, force: true });
  }

  console.log(`ALL ${passed}/${cases.length} Track 10B live ngspice -b SPICE checks PASSED.`);
  return { status: 'passed', checkedCases: passed };
}

const isMain = process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1];
if (isMain) {
  const args = process.argv.slice(2);
  const dumpIdx = args.indexOf('--dump');
  if (dumpIdx < 0 || !args[dumpIdx + 1]) {
    console.error('Usage: node scripts/v4-oracles/track10b-spice-ngspice-oracle.mjs --dump <path> [--require-live]');
    process.exit(2);
  }
  const requireLive = args.includes('--require-live');
  runTrack10bAudit(args[dumpIdx + 1], requireLive);
}