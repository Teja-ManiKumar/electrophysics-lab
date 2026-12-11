#!/usr/bin/env node
/**
 * Track 6A — Live ngspice -b Differential Oracle for Hostile Nonlinear SPICE.
 *
 * Audits `ep-circuit` against live `ngspice -b` on:
 * - 6 nonlinear DC operating points (1N4148, 5.1 V Zener breakdown, 2N2222
 *   active/saturated/diff-pair, hierarchical .SUBCKT)
 * - 4 stiff / hard-switching TR-BDF2 .TRAN waveforms (1e6x stiff RC L-stability,
 *   half-wave rectifier ripple, PWL diode clipper, inductive BJT flyback switch)
 * - 4 fail-closed DC topology diagnostics
 *
 * Every ngspice batch deck is synthesized directly from the dump's own
 * `spiceDeck` string (zero parallel copy drift). Temp artifacts stay strictly
 * under $RUNNER_TEMP (or os.tmpdir()) so the tracked git tree remains clean.
 *
 * Usage:
 *   node scripts/v4-oracles/ngspice-nonlinear-differential.mjs --dump <path> [--require-live]
 */

import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

export const TRACK6A_DUMP_FORMAT = 'invention-lab/track6a-nonlinear-spice-oracle/1';
// Match ep-circuit's VT_300K (T = 300.0 K = 26.85 C) exactly in ngspice.
export const NGSPICE_NONLINEAR_OPTIONS =
  '.options temp=26.85 tnom=26.85 reltol=1e-6 abstol=1e-12 vntol=1e-6 gmin=1e-12';

export function artifactRoot() {
  return process.env.RUNNER_TEMP ?? tmpdir();
}

export function findNgspice() {
  try {
    const probe = execFileSync(
      process.platform === 'win32' ? 'where' : 'which',
      ['ngspice'],
      { encoding: 'utf8', timeout: 10_000, stdio: ['ignore', 'pipe', 'ignore'] },
    ).trim();
    return probe.length > 0 ? 'ngspice' : null;
  } catch {
    return null;
  }
}

/** Strip trailing `.end` from a SPICE deck before injecting `.options`/`.control`. */
export function stripEndDirective(spiceDeck) {
  return spiceDeck
    .replace(/\r\n/g, '\n')
    .split('\n')
    .filter((line) => line.trim().toLowerCase() !== '.end')
    .join('\n')
    .trimEnd();
}

/** Build an ngspice batch `.op` deck from the dump's own `spiceDeck`. */
export function buildNonlinearDcDeck(caseDump) {
  const body = stripEndDirective(caseDump.spiceDeck);
  const printExprs = caseDump.probeNodes.map((n) => `v(${n})`).join(' ');
  return [
    body,
    NGSPICE_NONLINEAR_OPTIONS,
    '.control',
    'set noaskquit',
    'set numdgt=12',
    'op',
    `print ${printExprs}`,
    'quit',
    '.endc',
    '.end',
    '',
  ].join('\n');
}

/** Build an ngspice batch `.tran` deck writing raw high-res samples via `wrdata`. */
export function buildNonlinearTranDeck(caseDump, outDataPath) {
  const body = stripEndDirective(caseDump.spiceDeck);
  const dtMax = Math.min(caseDump.dtS * 0.25, caseDump.tStopS / 400);
  const vecs = caseDump.probeNodes.map((n) => `v(${n})`).join(' ');
  const safeOut = outDataPath.replace(/\\/g, '/');
  return [
    body,
    NGSPICE_NONLINEAR_OPTIONS,
    '.control',
    'set noaskquit',
    'set numdgt=12',
    'set wr_singlescale',
    `tran ${caseDump.dtS} ${caseDump.tStopS} 0 ${dtMax}`,
    `wrdata ${safeOut} ${vecs}`,
    'quit',
    '.endc',
    '.end',
    '',
  ].join('\n');
}

/** Parse `v(node) = <float>` lines from ngspice batch stdout. */
export function parseNgspiceOpOutput(stdout, probeNodes) {
  const found = new Map();
  const rx = /^\s*v\(([^)]+)\)\s*=\s*([+-]?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)/i;
  for (const raw of stdout.split(/\r?\n/)) {
    const m = raw.match(rx);
    if (m) {
      found.set(m[1].trim().toLowerCase(), Number(m[2]));
    }
  }
  const result = {};
  for (const node of probeNodes) {
    const val = found.get(node.toLowerCase());
    if (typeof val !== 'number' || !Number.isFinite(val)) {
      throw new Error(`ngspice .op output missing v(${node})`);
    }
    result[node] = val;
  }
  return result;
}

/**
 * Parse `wrdata` (with `set wr_singlescale`): columns are `[time, v1, v2, ...]`.
 * Skips blank lines and any non-numeric header row.
 */
export function parseWrdata(content, probeNodes) {
  const times = [];
  const series = Object.fromEntries(probeNodes.map((n) => [n, []]));
  const expectedCols = 1 + probeNodes.length;

  for (const raw of content.split(/\r?\n/)) {
    const trimmed = raw.trim();
    if (!trimmed) continue;
    const parts = trimmed.split(/\s+/);
    if (parts.length < expectedCols) continue;
    const nums = parts.slice(0, expectedCols).map(Number);
    if (nums.some((x) => !Number.isFinite(x))) continue;
    times.push(nums[0]);
    for (let i = 0; i < probeNodes.length; i += 1) {
      series[probeNodes[i]].push(nums[1 + i]);
    }
  }

  if (times.length < 2) {
    throw new Error(`wrdata parsed fewer than 2 samples (${times.length})`);
  }
  return { times, series };
}

/** Linearly interpolate a monotonically increasing reference waveform `(refT, refV)` at `queryT`. */
export function interpolateSeries(refT, refV, queryT) {
  const out = new Array(queryT.length);
  let j = 0;
  const last = refT.length - 1;
  for (let i = 0; i < queryT.length; i += 1) {
    const t = queryT[i];
    if (t <= refT[0]) {
      out[i] = refV[0];
      continue;
    }
    if (t >= refT[last]) {
      out[i] = refV[last];
      continue;
    }
    while (j + 1 < last && refT[j + 1] < t) {
      j += 1;
    }
    const t0 = refT[j];
    const t1 = refT[j + 1];
    const span = t1 - t0;
    const alpha = span > 0 ? (t - t0) / span : 0;
    out[i] = refV[j] + alpha * (refV[j + 1] - refV[j]);
  }
  return out;
}

export function waveformMetrics(epVals, ngVals) {
  if (epVals.length !== ngVals.length || epVals.length === 0) {
    throw new Error(`waveform length mismatch: ep=${epVals.length} vs ng=${ngVals.length}`);
  }
  let sumSq = 0;
  let maxAbs = 0;
  let epMin = Infinity;
  let epMax = -Infinity;
  let ngMin = Infinity;
  let ngMax = -Infinity;
  for (let i = 0; i < epVals.length; i += 1) {
    const e = epVals[i];
    const g = ngVals[i];
    const d = Math.abs(e - g);
    sumSq += d * d;
    if (d > maxAbs) maxAbs = d;
    if (e < epMin) epMin = e;
    if (e > epMax) epMax = e;
    if (g < ngMin) ngMin = g;
    if (g > ngMax) ngMax = g;
  }
  return {
    rmseV: Math.sqrt(sumSq / epVals.length),
    maxAbsV: maxAbs,
    epMinV: epMin,
    epMaxV: epMax,
    ngMinV: ngMin,
    ngMaxV: ngMax,
    peakDeltaV: Math.max(Math.abs(epMax - ngMax), Math.abs(epMin - ngMin)),
  };
}

export function verifyTopologyChecks(dump) {
  const failures = [];
  if (!Array.isArray(dump.topologyChecks) || dump.topologyChecks.length < 4) {
    failures.push('missing topologyChecks in dump');
    return failures;
  }
  for (const chk of dump.topologyChecks) {
    if (chk.valid !== chk.expectValid) {
      failures.push(`${chk.id}: expected valid=${chk.expectValid}, got ${chk.valid}`);
    }
  }
  return failures;
}

export function runNonlinearDifferential(dump, { requireLive = false } = {}) {
  if (dump?.format !== TRACK6A_DUMP_FORMAT) {
    throw new Error(`unexpected dump format: ${dump?.format}`);
  }
  if (!Array.isArray(dump.cases) || dump.cases.length < 10) {
    throw new Error(`expected >= 10 cases, got ${dump?.cases?.length ?? 0}`);
  }

  const topoFailures = verifyTopologyChecks(dump);
  if (topoFailures.length > 0) {
    throw new Error(`topology diagnostic failures: ${topoFailures.join('; ')}`);
  }

  const ngspiceBin = findNgspice();
  if (!ngspiceBin) {
    const msg = `TRACK6A-NGSPICE-ORACLE-SKIP: ngspice binary not found on PATH (${dump.cases.length} cases + ${dump.topologyChecks.length} topology checks verified on ep-circuit side only).`;
    if (requireLive) {
      throw new Error(`FAIL-CLOSED (--require-live): ${msg}`);
    }
    console.log(msg);
    console.error(msg);
    return { skipped: true, passed: false, results: [] };
  }

  const workDir = mkdtempSync(join(artifactRoot(), 'track6a-ngspice-'));
  const results = [];
  const failures = [];

  try {
    for (const c of dump.cases) {
      if (c.kind === 'dc') {
        const deckPath = join(workDir, `${c.id}.cir`);
        writeFileSync(deckPath, buildNonlinearDcDeck(c), 'utf8');
        const stdout = execFileSync(ngspiceBin, ['-b', deckPath], {
          encoding: 'utf8',
          timeout: 30_000,
          maxBuffer: 16 * 1024 * 1024,
        });
        const ngVoltages = parseNgspiceOpOutput(stdout, c.probeNodes);
        let maxErrV = 0;
        const perNode = {};
        for (const node of c.probeNodes) {
          const epV = c.epCircuit.nodeVoltages[node];
          const ngV = ngVoltages[node];
          const errV = Math.abs(epV - ngV);
          if (errV > maxErrV) maxErrV = errV;
          perNode[node] = { epV, ngV, errV };
        }
        const ok = maxErrV <= c.toleranceV;
        if (!ok) {
          failures.push(
            `${c.id} (DC): maxErr=${maxErrV.toExponential(3)} V > tol=${c.toleranceV} V`,
          );
        }
        results.push({ id: c.id, kind: 'dc', ok, maxErrV, toleranceV: c.toleranceV, perNode });
      } else if (c.kind === 'tran') {
        const deckPath = join(workDir, `${c.id}.cir`);
        const outDataPath = join(workDir, `${c.id}.dat`);
        writeFileSync(deckPath, buildNonlinearTranDeck(c, outDataPath), 'utf8');
        execFileSync(ngspiceBin, ['-b', deckPath], {
          encoding: 'utf8',
          timeout: 60_000,
          maxBuffer: 16 * 1024 * 1024,
        });
        const rawData = readFileSync(outDataPath, 'utf8');
        const { times: ngT, series: ngSeries } = parseWrdata(rawData, c.probeNodes);

        let worstRmseV = 0;
        let worstPeakDeltaV = 0;
        const perNode = {};
        for (const node of c.probeNodes) {
          const epWave = c.epCircuit.nodeWaveforms[node];
          const ngInterp = interpolateSeries(ngT, ngSeries[node], c.epCircuit.timesS);
          const m = waveformMetrics(epWave, ngInterp);
          if (m.rmseV > worstRmseV) worstRmseV = m.rmseV;
          if (m.peakDeltaV > worstPeakDeltaV) worstPeakDeltaV = m.peakDeltaV;
          perNode[node] = m;
        }

        let lStabOk = true;
        if (c.lStabilityBounds) {
          const { node, minV, maxV } = c.lStabilityBounds;
          const wave = c.epCircuit.nodeWaveforms[node];
          for (const v of wave) {
            if (v < minV || v > maxV) {
              lStabOk = false;
              failures.push(`${c.id} (TRAN L-stability): ${node}=${v} outside [${minV}, ${maxV}]`);
              break;
            }
          }
        }

        const ok =
          lStabOk && worstRmseV <= c.rmseToleranceV && worstPeakDeltaV <= c.peakToleranceV;
        if (!ok) {
          failures.push(
            `${c.id} (TRAN): rmse=${worstRmseV.toExponential(3)} V (tol ${c.rmseToleranceV}), peakDelta=${worstPeakDeltaV.toExponential(3)} V (tol ${c.peakToleranceV})`,
          );
        }
        results.push({
          id: c.id,
          kind: 'tran',
          ok,
          worstRmseV,
          rmseToleranceV: c.rmseToleranceV,
          worstPeakDeltaV,
          peakToleranceV: c.peakToleranceV,
          perNode,
        });
      } else {
        failures.push(`${c.id}: unsupported case kind '${c.kind}'`);
      }
    }
  } finally {
    rmSync(workDir, { recursive: true, force: true });
  }

  for (const r of results) {
    if (r.kind === 'dc') {
      console.log(
        `[PASS=${r.ok}] ${r.id.padEnd(26)} DC   maxErr=${(r.maxErrV * 1e3).toFixed(3)} mV (tol ${(r.toleranceV * 1e3).toFixed(1)} mV)`,
      );
    } else {
      console.log(
        `[PASS=${r.ok}] ${r.id.padEnd(26)} TRAN rmse=${(r.worstRmseV * 1e3).toFixed(3)} mV (tol ${(r.rmseToleranceV * 1e3).toFixed(1)} mV) | peakDelta=${(r.worstPeakDeltaV * 1e3).toFixed(3)} mV`,
      );
    }
  }

  if (failures.length > 0) {
    throw new Error(`Track 6A live ngspice differential FAILED:\n  - ${failures.join('\n  - ')}`);
  }
  console.log(
    `TRACK6A-NGSPICE-ORACLE-PASS: ${results.length}/${results.length} nonlinear DC & TR-BDF2 TRAN cases + ${dump.topologyChecks.length} topology diagnostics verified against live ngspice.`,
  );
  return { skipped: false, passed: true, results };
}

function main() {
  const argv = process.argv.slice(2);
  const requireLive = argv.includes('--require-live');
  const dumpIdx = argv.indexOf('--dump');
  const dumpPath = dumpIdx >= 0 && dumpIdx + 1 < argv.length ? argv[dumpIdx + 1] : null;
  if (!dumpPath) {
    throw new Error('Usage: ngspice-nonlinear-differential.mjs --dump <json-path> [--require-live]');
  }
  const dump = JSON.parse(readFileSync(dumpPath, 'utf8'));
  runNonlinearDifferential(dump, { requireLive });
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  main();
}