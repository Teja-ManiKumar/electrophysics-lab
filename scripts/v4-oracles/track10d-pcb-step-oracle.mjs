#!/usr/bin/env node
/**
 * Track 10D (#185) — Live `kicad-cli` PCB DRC/Export + STEP & KiCad-Sch
 * Differential Oracle on Wave 10D A*-Routed & 2D-Polygon-Poured 4-Layer Assemblies.
 */

import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  artifactRoot,
  findKicadCli,
  parseKicadDrcReport,
  sha256Hex,
} from './track6c-pcb-oracle.mjs';

export const TRACK10D_DUMP_SCHEMA = 'ep-pcb-wave10d-oracle/1';

export function verifyWave10dDumpSeal(rawText) {
  let env;
  try {
    env = JSON.parse(rawText);
  } catch (err) {
    return { ok: false, reason: `Invalid JSON envelope: ${err.message}` };
  }
  if (!env || env.schema !== TRACK10D_DUMP_SCHEMA || env.crateName !== 'ep-pcb') {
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
  const clean = payload?.cleanBoard;
  const neg = payload?.shortNegCtrl;
  if (!clean || !neg) {
    return { ok: false, reason: 'Missing cleanBoard or shortNegCtrl' };
  }
  if (sha256Hex(Buffer.from(clean.kicadPcb, 'utf8')) !== clean.kicadPcbSha256) {
    return { ok: false, reason: 'cleanBoard kicadPcb SHA-256 mismatch' };
  }
  if (sha256Hex(Buffer.from(clean.kicadSch, 'utf8')) !== clean.kicadSchSha256) {
    return { ok: false, reason: 'cleanBoard kicadSch SHA-256 mismatch' };
  }
  if (sha256Hex(Buffer.from(clean.stepText, 'utf8')) !== clean.stepSha256) {
    return { ok: false, reason: 'cleanBoard stepText SHA-256 mismatch' };
  }
  if (sha256Hex(Buffer.from(neg.kicadPcb, 'utf8')) !== neg.kicadPcbSha256) {
    return { ok: false, reason: 'shortNegCtrl kicadPcb SHA-256 mismatch' };
  }
  if (!clean.stepText.startsWith('ISO-10303-21;') || !clean.stepText.trim().endsWith('END-ISO-10303-21;')) {
    return { ok: false, reason: 'STEP text missing ISO-10303-21 framing' };
  }
  return { ok: true, payload };
}

export function runTrack10dAudit(dumpPath, requireLive = false) {
  const raw = readFileSync(dumpPath, 'utf8');
  const seal = verifyWave10dDumpSeal(raw);
  if (!seal.ok) {
    throw new Error(`Wave 10D dump seal verification failed: ${seal.reason}`);
  }
  const { cleanBoard, shortNegCtrl } = seal.payload;
  const kicad = findKicadCli();

  if (!kicad) {
    if (requireLive) {
      throw new Error('Missing live kicad-cli executable for Track 10D audit');
    }
    console.log(
      `TRACK10D-PCB-SKIP: Seal verified (cleanBoard + shortNegCtrl + STEP + kicad_sch SHA-256 intact). kicad-cli not present locally.`,
    );
    return { status: 'skipped' };
  }

  const tmpDir = mkdtempSync(join(artifactRoot(), 'track10d-pcb-'));
  try {
    const cleanPcbPath = join(tmpDir, 'clean.kicad_pcb');
    const cleanDrcPath = join(tmpDir, 'clean_drc.json');
    const shortPcbPath = join(tmpDir, 'short.kicad_pcb');
    const shortDrcPath = join(tmpDir, 'short_drc.json');
    const gerberDir = join(tmpDir, 'gerbers');
    mkdirSync(gerberDir, { recursive: true });

    writeFileSync(cleanPcbPath, cleanBoard.kicadPcb, 'utf8');
    writeFileSync(shortPcbPath, shortNegCtrl.kicadPcb, 'utf8');

    execFileSync(
      kicad.bin,
      ['pcb', 'drc', '--format', 'json', '--severity-all', '--output', cleanDrcPath, cleanPcbPath],
      { encoding: 'utf8', timeout: 60_000 },
    );
    const cleanRep = parseKicadDrcReport(JSON.parse(readFileSync(cleanDrcPath, 'utf8')));
    if (!cleanRep.clean) {
      throw new Error(
        `[FAIL] Live kicad-cli DRC failed on Wave 10D routed/poured board: ${JSON.stringify(cleanRep)}`,
      );
    }

    execFileSync(
      kicad.bin,
      ['pcb', 'export', 'gerbers', '--output', gerberDir, cleanPcbPath],
      { encoding: 'utf8', timeout: 60_000 },
    );
    const gerbers = readdirSync(gerberDir);
    if (gerbers.length < 3) {
      throw new Error(`[FAIL] kicad-cli exported fewer than 3 Gerber layers: ${gerbers.join(', ')}`);
    }

    execFileSync(
      kicad.bin,
      ['pcb', 'drc', '--format', 'json', '--severity-all', '--output', shortDrcPath, shortPcbPath],
      { encoding: 'utf8', timeout: 60_000 },
    );
    const shortRep = parseKicadDrcReport(JSON.parse(readFileSync(shortDrcPath, 'utf8')));
    if (shortRep.errorCount < 1) {
      throw new Error(
        `[FAIL] Live kicad-cli DRC negative control did NOT catch copper short: ${JSON.stringify(shortRep)}`,
      );
    }

    console.log(
      `[PASS] Live KiCad ${cleanRep.kicadVersion}: cleanBoard DRC=0 & unconnected=0 (${gerbers.length} Gerbers plotted), shortNegCtrl caught ${shortRep.errorCount} error(s), STEP solids=${cleanBoard.stepReport.solidCount}`,
    );
    return { status: 'passed' };
  } finally {
    rmSync(tmpDir, { recursive: true, force: true });
  }
}

const isMain = process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1];
if (isMain) {
  const args = process.argv.slice(2);
  const dumpIdx = args.indexOf('--dump');
  if (dumpIdx < 0 || !args[dumpIdx + 1]) {
    console.error('Usage: node scripts/v4-oracles/track10d-pcb-step-oracle.mjs --dump <path> [--require-live]');
    process.exit(2);
  }
  runTrack10dAudit(args[dumpIdx + 1], args.includes('--require-live'));
}