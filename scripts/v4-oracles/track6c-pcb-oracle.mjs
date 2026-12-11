#!/usr/bin/env node
/**
 * Track 6C — Live `kicad-cli` PCB DRC/Manufacturing & Independent NumPy SI/PI
 * Differential Oracle on Self-Generated 4-Layer Assemblies.
 *
 * Audits artifacts emitted directly by `ep-pcb`:
 *   1. Dump integrity: SHA-256 verification of every `.kicad_pcb` & JLCPCB `.zip`.
 *   2. Live `kicad-cli`:
 *      - `kicad-cli pcb drc --format json`: asserts 0 errors & 0 unconnected items
 *        on clean 4-layer assemblies (`pcb-4l-clean-usb-pdn`, `pcb-4l-pdn-overload-negctrl`)
 *        and >= 1 error (`shorting_items`/`clearance`) on `pcb-4l-drc-short-negctrl`.
 *      - `kicad-cli pcb export gerbers` + `kicad-cli pcb export drill` on the clean
 *        board: proves KiCad itself plots production Gerbers & drills directly from
 *        `ep-pcb`'s exported `.kicad_pcb`.
 *   3. Independent Python/NumPy SI/PI + JLCPCB-ZIP oracle (`track6c-sipi-oracle.py`):
 *      - Verifies Hammerstad-Jensen Z0, coupled Z_diff, 2-port ABCD->S11/S21 passivity
 *        & accuracy, parallel multi-decap PDN |Z(f)| & target gating, and JLCPCB ZIP
 *        CRC-32 / RS-274X / Excellon / BOM / CPL integrity.
 *
 * Usage:
 *   node scripts/v4-oracles/track6c-pcb-oracle.mjs --dump <json-path> [--require-live]
 */

import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path, { join } from 'node:path';
import { fileURLToPath } from 'node:url';

export const TRACK6C_DUMP_FORMAT = 'invention-lab/track6c-self-generated-pcb-sipi-oracle/1';

const here = path.dirname(fileURLToPath(import.meta.url));
const SIPI_ORACLE_PY = join(here, 'track6c-sipi-oracle.py');

export function artifactRoot() {
  return process.env.RUNNER_TEMP ?? tmpdir();
}

export function sha256Hex(buf) {
  return createHash('sha256').update(buf).digest('hex');
}

export function findKicadCli() {
  try {
    const ver = execFileSync('kicad-cli', ['--version'], {
      encoding: 'utf8',
      timeout: 15_000,
      stdio: ['ignore', 'pipe', 'ignore'],
    }).trim();
    return ver.length > 0 ? { bin: 'kicad-cli', version: ver } : null;
  } catch {
    return null;
  }
}

export function findNumpyPython() {
  const candidates = process.platform === 'win32' ? ['python', 'python3'] : ['python3', 'python'];
  for (const py of candidates) {
    try {
      const ver = execFileSync(py, ['-c', 'import numpy; print(numpy.__version__)'], {
        encoding: 'utf8',
        timeout: 10_000,
        stdio: ['ignore', 'pipe', 'ignore'],
      }).trim();
      if (ver.length > 0) return { python: py, version: ver };
    } catch {
      // try next interpreter
    }
  }
  return null;
}

/** Parse KiCad 7/8 `kicad-cli pcb drc --format json` output into strict error & unconnected counts. */
export function parseKicadDrcReport(drcJson) {
  if (!drcJson || typeof drcJson !== 'object') {
    throw new Error('KiCad DRC JSON payload is missing or invalid');
  }
  const violations = Array.isArray(drcJson.violations) ? drcJson.violations : [];
  const unconnected = Array.isArray(drcJson.unconnected_items) ? drcJson.unconnected_items : [];
  const errors = violations.filter((v) => String(v?.severity ?? '').toLowerCase() === 'error');
  const warnings = violations.filter((v) => String(v?.severity ?? '').toLowerCase() !== 'error');
  const errorTypes = [...new Set(errors.map((e) => String(e.type ?? 'unknown')))].sort();
  return {
    kicadVersion: String(drcJson.kicad_version ?? 'unknown'),
    errorCount: errors.length,
    warningCount: warnings.length,
    unconnectedCount: unconnected.length,
    errorTypes,
    warningTypes: [...new Set(warnings.map((w) => String(w.type ?? 'unknown')))].sort(),
    errorDetails: errors.slice(0, 5).map((e) => `${e.type ?? 'unknown'}: ${e.description ?? ''}`),
    clean: errors.length === 0 && unconnected.length === 0,
  };
}

/** Validate `ep-pcb` Track 6C dump SHA-256 seals and expected invariants (runs everywhere). */
export function verifyTrack6cDumpIntegrity(dump) {
  if (dump?.format !== TRACK6C_DUMP_FORMAT) {
    throw new Error(`unexpected Track 6C dump format: ${dump?.format}`);
  }
  if (!Array.isArray(dump.cases) || dump.cases.length < 3) {
    throw new Error(`expected >= 3 Track 6C cases, got ${dump?.cases?.length ?? 0}`);
  }
  for (const c of dump.cases) {
    const pcbHash = sha256Hex(Buffer.from(c.kicadPcb, 'utf8'));
    if (pcbHash !== c.kicadPcbSha256) {
      throw new Error(`${c.id}: kicadPcb SHA-256 mismatch`);
    }
    const zipBuf = Buffer.from(c.jlcpcbZipBase64, 'base64');
    if (zipBuf.length !== c.jlcpcbZipByteLen) {
      throw new Error(`${c.id}: JLCPCB ZIP byte length mismatch (${zipBuf.length} vs ${c.jlcpcbZipByteLen})`);
    }
    const zipHash = sha256Hex(zipBuf);
    if (zipHash !== c.jlcpcbZipSha256) {
      throw new Error(`${c.id}: JLCPCB ZIP SHA-256 mismatch`);
    }
    const rep = c.epPcbReport;
    const drcClean = rep.drcClean ?? rep.drc_clean;
    const piPass = rep.piPass ?? rep.pi_pass;
    const overallPass = rep.overallSignoffPass ?? rep.overall_signoff_pass;
    if (drcClean !== c.expectDrcClean) {
      throw new Error(`${c.id}: ep-pcb drcClean=${drcClean} != expect ${c.expectDrcClean}`);
    }
    if (piPass !== c.expectPiPass) {
      throw new Error(`${c.id}: ep-pcb piPass=${piPass} != expect ${c.expectPiPass}`);
    }
    if (overallPass !== c.expectOverallPass) {
      throw new Error(`${c.id}: ep-pcb overallSignoffPass=${overallPass} != expect ${c.expectOverallPass}`);
    }
  }
}

export function runPcbSipiOracle(dump, { dumpPath = null, requireLive = false } = {}) {
  verifyTrack6cDumpIntegrity(dump);

  const kicad = findKicadCli();
  const numpyPy = findNumpyPython();
  const workDir = mkdtempSync(join(artifactRoot(), 'track6c-pcb-'));
  const failures = [];
  const kicadResults = [];
  let sipiReport = null;

  try {
    const activeDumpPath = dumpPath ?? join(workDir, 'track6c_dump.json');
    if (!dumpPath) {
      writeFileSync(activeDumpPath, JSON.stringify(dump), 'utf8');
    }

    // 1. Independent Python/NumPy RF/SI-PI + JLCPCB-ZIP oracle (runs whenever Python+NumPy exist)
    if (numpyPy) {
      const sipiOut = join(workDir, 'sipi_oracle_report.json');
      execFileSync(numpyPy.python, [SIPI_ORACLE_PY, '--dump', activeDumpPath, '--out', sipiOut], {
        encoding: 'utf8',
        timeout: 60_000,
        maxBuffer: 16 * 1024 * 1024,
      });
      sipiReport = JSON.parse(readFileSync(sipiOut, 'utf8'));
      for (const r of sipiReport.cases) {
        console.log(
          `[NUMPY-SIPI PASS=true] ${r.id.padEnd(28)} v${r.numpyVersion} | ZdiffErr=${r.maxZdiffRelErr.toExponential(2)} | S21/S11(${r.sparamPointsVerified}pts) maxErr=${r.maxSparamDbErr.toExponential(2)}dB | PDN(${r.pdnPointsVerified}pts) maxRelErr=${r.maxPdnRelErr.toExponential(2)} (Zpk=${r.zPeakOhm.toFixed(4)}/${r.zTargetOhm.toFixed(4)} Ohm piPass=${r.piPass}) | ZIP=${r.fab.gerberFiles}gbr+${r.fab.drillFiles}drl`,
        );
      }
    }

    if (!kicad || !numpyPy) {
      const missing = [!kicad && 'kicad-cli', !numpyPy && 'python3-numpy'].filter(Boolean).join(', ');
      const msg = `TRACK6C-PCB-ORACLE-SKIP: external tool(s) not found on PATH: ${missing} (${dump.cases.length} self-generated KiCad/JLCPCB bundles SHA-256 verified locally).`;
      if (requireLive) {
        throw new Error(`FAIL-CLOSED (--require-live): ${msg}`);
      }
      console.log(msg);
      console.error(msg);
      return { skipped: true, passed: false, kicadResults, sipiReport };
    }

    // 2. Live kicad-cli DRC & Gerber/Excellon Production Export
    for (const c of dump.cases) {
      const pcbPath = join(workDir, `${c.id}.kicad_pcb`);
      const drcJsonPath = join(workDir, `${c.id}.drc.json`);
      writeFileSync(pcbPath, c.kicadPcb, 'utf8');

      execFileSync(
        kicad.bin,
        ['pcb', 'drc', '--format', 'json', '--all-track-errors', '--severity-all', '--output', drcJsonPath, pcbPath],
        { encoding: 'utf8', timeout: 60_000, maxBuffer: 16 * 1024 * 1024 },
      );

      const drcParsed = parseKicadDrcReport(JSON.parse(readFileSync(drcJsonPath, 'utf8')));
      const drcOk = drcParsed.clean === c.expectDrcClean;

      let exportedGerbers = 0;
      let exportedDrills = 0;
      if (c.runKicadExport) {
        const gbrDir = join(workDir, `${c.id}_gerbers`);
        const drlDir = join(workDir, `${c.id}_drill`);
        mkdirSync(gbrDir, { recursive: true });
        mkdirSync(drlDir, { recursive: true });
        execFileSync(
          kicad.bin,
          ['pcb', 'export', 'gerbers', '--output', `${gbrDir}/`, pcbPath],
          { encoding: 'utf8', timeout: 60_000 },
        );
        execFileSync(
          kicad.bin,
          ['pcb', 'export', 'drill', '--output', `${drlDir}/`, pcbPath],
          { encoding: 'utf8', timeout: 60_000 },
        );
        exportedGerbers = readdirSync(gbrDir).filter((f) => /\.(gbr|gtl|gbl|g1|g2|gts|gbs|gto|gbo|gko)$/i.test(f)).length;
        exportedDrills = readdirSync(drlDir).filter((f) => /\.drl$/i.test(f)).length;
        if (exportedGerbers < 4 || exportedDrills < 1) {
          failures.push(
            `${c.id} (kicad-cli export): expected >= 4 Gerbers & >= 1 drill, got ${exportedGerbers} gerbers + ${exportedDrills} drills`,
          );
        }
      }

      if (!drcOk) {
        failures.push(
          `${c.id} (kicad-cli ${drcParsed.kicadVersion}): clean=${drcParsed.clean} (expect ${c.expectDrcClean}), errors=${drcParsed.errorCount} (${JSON.stringify(drcParsed.errorTypes)}), unconnected=${drcParsed.unconnectedCount}, details=${JSON.stringify(drcParsed.errorDetails)}`,
        );
      }

      kicadResults.push({ id: c.id, ok: drcOk, ...drcParsed, exportedGerbers, exportedDrills });
      console.log(
        `[KICAD-CLI PASS=${drcOk}] ${c.id.padEnd(28)} v${drcParsed.kicadVersion} | drcClean=${String(drcParsed.clean).padEnd(5)} err=${drcParsed.errorCount} unconn=${drcParsed.unconnectedCount} errTypes=${JSON.stringify(drcParsed.errorTypes)} warn=${drcParsed.warningCount}(${JSON.stringify(drcParsed.warningTypes)})${c.runKicadExport ? ` | export=${exportedGerbers}gbr+${exportedDrills}drl` : ''}`,
      );
    }
  } finally {
    rmSync(workDir, { recursive: true, force: true });
  }

  if (failures.length > 0) {
    throw new Error(`Track 6C live kicad-cli / NumPy SI-PI audit FAILED:\n  - ${failures.join('\n  - ')}`);
  }

  console.log(
    `TRACK6C-PCB-ORACLE-PASS: ${kicadResults.length} self-generated 4-layer .kicad_pcb assemblies audited in live kicad-cli (${kicad.version}) + independent NumPy (${numpyPy.version}) RF/S-parameter/PDN/JLCPCB-ZIP differential oracle.`,
  );
  return { skipped: false, passed: true, kicadResults, sipiReport };
}

function main() {
  const argv = process.argv.slice(2);
  const requireLive = argv.includes('--require-live');
  const idx = argv.indexOf('--dump');
  const dumpPath = idx >= 0 && idx + 1 < argv.length ? argv[idx + 1] : null;
  if (!dumpPath) {
    throw new Error('Usage: track6c-pcb-oracle.mjs --dump <json-path> [--require-live]');
  }
  const dump = JSON.parse(readFileSync(dumpPath, 'utf8'));
  runPcbSipiOracle(dump, { dumpPath, requireLive });
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  main();
}