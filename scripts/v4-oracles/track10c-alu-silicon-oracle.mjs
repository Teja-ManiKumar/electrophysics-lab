#!/usr/bin/env node
/**
 * Track 10C (#184) — Live KLayout C++ (Met1-Met4 + Tap DRC & Golden-Schematic LVS)
 * + Live OpenSTA (3-Corner FF/TT/SS Pre-Route vs Post-Layout `read_spef`) Audit
 * on Frontier 2 Hierarchical Multi-Bit ALUs (`alu2`, `alu4`, `alu2_defect`).
 *
 * Usage:
 *   node scripts/v4-oracles/track10c-alu-silicon-oracle.mjs --dump <path> [--lib-dir <dir>] [--require-live]
 */

import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import path, { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  SKY130_CORNERS,
  artifactRoot,
  findBinary,
  findKlayoutPython,
  mutateSpiceForLvsNegCtrl,
  parseOpenStaReport,
  sha256Hex,
} from './track6b-silicon-oracle.mjs';

export const TRACK10C_DUMP_SCHEMA = 'ep-chip-wave10c-alu-oracle/1';

const here = path.dirname(fileURLToPath(import.meta.url));
const KLAYOUT_AUDIT_PY = join(here, 'klayout-sky130-audit.py');

export function verifyWave10cDumpSeal(rawText) {
  let env;
  try {
    env = JSON.parse(rawText);
  } catch (err) {
    return { ok: false, reason: `Invalid JSON envelope: ${err.message}` };
  }
  if (!env || env.schema !== TRACK10C_DUMP_SCHEMA || env.crateName !== 'ep-chip') {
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
  if (!Array.isArray(payload.designs) || payload.designs.length < 3) {
    return { ok: false, reason: 'Missing required Wave 10C ALU designs (expected >= 3)' };
  }
  for (const entry of payload.designs) {
    const r = entry?.result;
    if (!r || !r.gdsiiBase64 || !r.spef || !r.mappedVerilog || !r.goldenSpiceNetlist) {
      return { ok: false, reason: `Design '${r?.designName ?? '?'}' missing required artifacts` };
    }
    const gdsBuf = Buffer.from(r.gdsiiBase64, 'base64');
    if (sha256Hex(gdsBuf) !== r.gdsiiSha256) {
      return { ok: false, reason: `GDSII SHA-256 mismatch on '${r.designName}'` };
    }
    if (sha256Hex(Buffer.from(r.spef, 'utf8')) !== r.spefSha256) {
      return { ok: false, reason: `SPEF SHA-256 mismatch on '${r.designName}'` };
    }
    if (sha256Hex(Buffer.from(r.mappedVerilog, 'utf8')) !== r.mappedVerilogSha256) {
      return { ok: false, reason: `Verilog SHA-256 mismatch on '${r.designName}'` };
    }
  }
  return { ok: true, payload };
}

/** Build an OpenSTA TCL script with optional IEEE 1481 `read_spef` post-layout back-annotation. */
export function buildPostLayoutSpefStaTcl({
  libPath,
  verilogPath,
  spefPath = null,
  topModule,
  clockPeriodNs = 20.0,
}) {
  const safeLib = libPath.replace(/\\/g, '/');
  const safeV = verilogPath.replace(/\\/g, '/');
  const lines = [
    `read_liberty "${safeLib}"`,
    `read_verilog "${safeV}"`,
    `link_design ${topModule}`,
  ];
  if (spefPath) {
    const safeSpef = spefPath.replace(/\\/g, '/');
    lines.push(`read_spef "${safeSpef}"`);
  }
  lines.push(
    `create_clock -name vclk -period ${clockPeriodNs}`,
    `set_input_delay 0.5 -clock vclk [all_inputs]`,
    `set_output_delay 0.5 -clock vclk [all_outputs]`,
    `report_checks -path_delay max -fields {slew cap input_pins} -digits 4`,
    '',
  );
  return lines.join('\n');
}

function runKlayoutAudit(pyBin, gdsPath, spicePath, outJsonPath) {
  const args = [KLAYOUT_AUDIT_PY, '--gds', gdsPath, '--out', outJsonPath];
  if (spicePath) {
    args.push('--spice', spicePath);
  }
  execFileSync(pyBin, args, { encoding: 'utf8', timeout: 60_000, maxBuffer: 16 * 1024 * 1024 });
  return JSON.parse(readFileSync(outJsonPath, 'utf8'));
}

function runOpenSta(staBin, tclText, tmpDir, tag) {
  const tclPath = join(tmpDir, `${tag}.tcl`);
  writeFileSync(tclPath, tclText, 'utf8');
  return execFileSync(staBin, ['-no_splash', '-exit', tclPath], {
    encoding: 'utf8',
    timeout: 60_000,
    maxBuffer: 16 * 1024 * 1024,
  });
}

export function runTrack10cAudit(dumpPath, libDir = null, requireLive = false) {
  const raw = readFileSync(dumpPath, 'utf8');
  const seal = verifyWave10cDumpSeal(raw);
  if (!seal.ok) {
    throw new Error(`Wave 10C dump seal verification failed: ${seal.reason}`);
  }
  const designs = seal.payload.designs;
  const klayout = findKlayoutPython();
  const staBin = findBinary('sta');
  const libsReady =
    libDir &&
    SKY130_CORNERS.every((c) => existsSync(join(libDir, c.file)));

  if (!klayout || !staBin || !libsReady) {
    if (requireLive) {
      throw new Error(
        `Missing live Track 10C silicon oracle prerequisites: klayout=${Boolean(klayout)}, sta=${Boolean(staBin)}, libs=${Boolean(libsReady)}`,
      );
    }
    console.log(
      `TRACK10C-SILICON-SKIP: Seal verified (${designs.length} ALU designs, GDSII+SPEF+Verilog SHA-256 intact). Live KLayout/OpenSTA/libs not all present locally.`,
    );
    return { status: 'skipped', checkedDesigns: designs.length };
  }

  const tmpDir = mkdtempSync(join(artifactRoot(), 'track10c-silicon-'));
  try {
    for (const entry of designs) {
      const r = entry.result;
      const gdsPath = join(tmpDir, `${r.designName}.gds`);
      const goldenSpicePath = join(tmpDir, `${r.designName}_golden.spice`);
      const vPath = join(tmpDir, `${r.designName}.v`);
      const spefPath = join(tmpDir, `${r.designName}.spef`);
      writeFileSync(gdsPath, Buffer.from(r.gdsiiBase64, 'base64'));
      writeFileSync(goldenSpicePath, r.goldenSpiceNetlist, 'utf8');
      writeFileSync(vPath, r.mappedVerilog, 'utf8');
      writeFileSync(spefPath, r.spef, 'utf8');

      if (entry.role === 'drc_negative_control') {
        const rep = runKlayoutAudit(
          klayout.python,
          gdsPath,
          null,
          join(tmpDir, `${r.designName}_drc.json`),
        );
        const polyW = rep.violations?.['Poly.min_width'] ?? 0;
        if (polyW < 1) {
          throw new Error(
            `[FAIL] DRC negative control '${r.designName}' expected Poly.min_width >= 1, got ${JSON.stringify(rep.violations)}`,
          );
        }
        console.log(
          `[PASS] KLayout DRC negative control '${r.designName}': caught Poly.min_width=${polyW}`,
        );
        continue;
      }

      // 1. Live KLayout C++ DRC=0 + full topological LVS against INDEPENDENT golden schematic!
      const rep = runKlayoutAudit(
        klayout.python,
        gdsPath,
        goldenSpicePath,
        join(tmpDir, `${r.designName}_audit.json`),
      );
      if (rep.totalViolations !== 0) {
        throw new Error(
          `[FAIL] KLayout DRC failed on '${r.designName}': ${JSON.stringify(rep.violations)}`,
        );
      }
      if (!rep.lvsPerformed || !rep.lvsMatch) {
        throw new Error(
          `[FAIL] KLayout golden-schematic LVS mismatch on '${r.designName}': ${JSON.stringify(rep)}`,
        );
      }
      if (rep.cellCount !== r.pnr.hierarchyCellMasters) {
        throw new Error(
          `[FAIL] Hierarchical GDSII cell count mismatch on '${r.designName}': klayout=${rep.cellCount} vs ep=${r.pnr.hierarchyCellMasters}`,
        );
      }

      // 2. Fail-closed LVS negative control on golden SPICE.
      const mutSpicePath = join(tmpDir, `${r.designName}_mut.spice`);
      writeFileSync(mutSpicePath, mutateSpiceForLvsNegCtrl(r.goldenSpiceNetlist), 'utf8');
      const mutRep = runKlayoutAudit(
        klayout.python,
        gdsPath,
        mutSpicePath,
        join(tmpDir, `${r.designName}_mut_audit.json`),
      );
      if (mutRep.lvsMatch !== false) {
        throw new Error(
          `[FAIL] KLayout LVS negative control did NOT reject mutated SPICE on '${r.designName}'`,
        );
      }

      console.log(
        `[PASS] KLayout C++ '${r.designName}': DRC=0 (Met1-Met4+Tap), golden LVS=MATCH (${rep.extractedNmos} NMOS + ${rep.extractedPmos} PMOS, ${rep.cellCount} hierarchical cells), LVS neg-ctrl=REJECTED`,
      );

      // 3. Live OpenSTA 3-Corner (FF / TT / SS) Pre-Route vs Post-Layout `read_spef`!
      const arrivalsPre = {};
      const arrivalsPost = {};
      for (const corner of SKY130_CORNERS) {
        const libPath = join(libDir, corner.file);
        const preOut = runOpenSta(
          staBin,
          buildPostLayoutSpefStaTcl({
            libPath,
            verilogPath: vPath,
            spefPath: null,
            topModule: r.designName,
            clockPeriodNs: entry.clockPeriodNs,
          }),
          tmpDir,
          `${r.designName}_${corner.id}_pre`,
        );
        const postOut = runOpenSta(
          staBin,
          buildPostLayoutSpefStaTcl({
            libPath,
            verilogPath: vPath,
            spefPath,
            topModule: r.designName,
            clockPeriodNs: entry.clockPeriodNs,
          }),
          tmpDir,
          `${r.designName}_${corner.id}_post`,
        );
        const pre = parseOpenStaReport(preOut);
        const post = parseOpenStaReport(postOut);
        if (post.status !== 'MET' || post.slackNs <= 0) {
          throw new Error(
            `[FAIL] OpenSTA post-layout SPEF timing violated on '${r.designName}' @ ${corner.id}: ${JSON.stringify(post)}`,
          );
        }
        if (post.arrivalNs < pre.arrivalNs - 1e-6) {
          throw new Error(
            `[FAIL] OpenSTA SPEF arrival (${post.arrivalNs} ns) < pre-route (${pre.arrivalNs} ns) on '${r.designName}' @ ${corner.id}`,
          );
        }
        arrivalsPre[corner.id] = pre.arrivalNs;
        arrivalsPost[corner.id] = post.arrivalNs;
      }

      if (!(arrivalsPost.ff < arrivalsPost.tt && arrivalsPost.tt < arrivalsPost.ss)) {
        throw new Error(
          `[FAIL] OpenSTA SPEF corner monotonicity violated on '${r.designName}': ${JSON.stringify(arrivalsPost)}`,
        );
      }
      console.log(
        `[PASS] OpenSTA read_spef '${r.designName}': FF=${arrivalsPost.ff.toFixed(4)}ns (+${(arrivalsPost.ff - arrivalsPre.ff).toFixed(4)}ns RC) < TT=${arrivalsPost.tt.toFixed(4)}ns (+${(arrivalsPost.tt - arrivalsPre.tt).toFixed(4)}ns RC) < SS=${arrivalsPost.ss.toFixed(4)}ns (+${(arrivalsPost.ss - arrivalsPre.ss).toFixed(4)}ns RC)`,
      );
    }
  } finally {
    rmSync(tmpDir, { recursive: true, force: true });
  }

  console.log(`ALL Wave 10C live KLayout (Met1-Met4 DRC/LVS) + OpenSTA (read_spef FF/TT/SS) checks PASSED.`);
  return { status: 'passed', checkedDesigns: designs.length };
}

const isMain = process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1];
if (isMain) {
  const args = process.argv.slice(2);
  const dumpIdx = args.indexOf('--dump');
  const libIdx = args.indexOf('--lib-dir');
  if (dumpIdx < 0 || !args[dumpIdx + 1]) {
    console.error(
      'Usage: node scripts/v4-oracles/track10c-alu-silicon-oracle.mjs --dump <path> [--lib-dir <dir>] [--require-live]',
    );
    process.exit(2);
  }
  runTrack10cAudit(
    args[dumpIdx + 1],
    libIdx >= 0 ? args[libIdx + 1] : null,
    args.includes('--require-live'),
  );
}