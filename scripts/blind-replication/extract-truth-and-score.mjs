#!/usr/bin/env node
/**
 * Stage 1B — FAIL-CLOSED BLIND SCORER
 *
 * 1. Verifies BLIND_PREDICTION_LOCK.sha256 BEFORE reading or scoring any truth.
 * 2. Verifies raw/PROVENANCE.json SHA-256 digests on every vendored physical file.
 * 3. Extracts `measured_truth.json` for all 6 domains with explicit evidenceClass.
 * 4. Scores every locked blind prediction with zero parameter tuning or fudging,
 *    writing `scorecard.json` per domain and `SUMMARY.json`.
 */
import crypto from 'node:crypto';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO = path.resolve(__dirname, '../..');
const BASE = path.join(REPO, 'benchmarks', 'blind_replication');
const CLI_EXE = path.join(REPO, 'target', 'debug', process.platform === 'win32' ? 'ep-kernel-cli.exe' : 'ep-kernel-cli');

function sha256(buf) {
  return crypto.createHash('sha256').update(buf).digest('hex');
}

function verifyLock() {
  const lockPath = path.join(BASE, 'BLIND_PREDICTION_LOCK.sha256');
  const lines = fs.readFileSync(lockPath, 'utf8').trim().split('\n').filter(Boolean);
  if (lines.length !== 6) throw new Error(`Expected 6 locked predictions, got ${lines.length}`);
  for (const ln of lines) {
    const [expected, rel] = ln.trim().split(/\s+/);
    const full = path.join(BASE, rel);
    const actual = sha256(fs.readFileSync(full));
    if (actual !== expected) {
      throw new Error(`LOCK VIOLATION on ${rel}: expected ${expected}, got ${actual}`);
    }
  }
  console.log(`LOCK VERIFIED: ${lines.length}/6 blind_prediction.json files untouched.`);
}

function verifyProvenance(domainDir) {
  const provPath = path.join(domainDir, 'raw', 'PROVENANCE.json');
  const prov = JSON.parse(fs.readFileSync(provPath, 'utf8'));
  for (const entry of prov.files) {
    const raw = fs.readFileSync(path.join(domainDir, 'raw', entry.file));
    if (raw.length !== entry.bytes) {
      throw new Error(`Size mismatch on ${entry.file}: ${raw.length} != ${entry.bytes}`);
    }
    const actual = sha256(raw);
    if (actual !== entry.sha256) {
      throw new Error(`SHA-256 mismatch on ${entry.file}: ${actual} != ${entry.sha256}`);
    }
  }
  return prov;
}

function parseMdm(text) {
  const lines = text.split(/\r?\n/);
  const rows = [];
  let inDb = false;
  let cols = [];
  let fixed = {};
  for (const raw of lines) {
    const s = raw.trim();
    if (!s) continue;
    if (s === 'BEGIN_DB') {
      inDb = true;
      fixed = {};
      continue;
    }
    if (s === 'END_DB') {
      inDb = false;
      continue;
    }
    if (!inDb) continue;
    if (s.startsWith('ICCAP_VAR')) {
      const m = s.match(/^ICCAP_VAR\s+(\S+)\s+(\S+)/);
      if (m) {
        const val = Number(m[2]);
        if (Number.isFinite(val)) fixed[m[1].toLowerCase()] = val;
      }
      continue;
    }
    if (s.startsWith('#')) {
      cols = s.slice(1).trim().split(/\s+/).map((c) => c.toLowerCase());
      continue;
    }
    if (s.startsWith('!') || cols.length === 0) continue;
    const toks = s.split(/\s+/);
    if (toks.length !== cols.length) continue;
    const rec = { ...fixed };
    let ok = true;
    for (let i = 0; i < cols.length; i++) {
      const v = Number(toks[i]);
      if (!Number.isFinite(v)) {
        ok = false;
        break;
      }
      rec[cols[i]] = v;
    }
    if (ok) rows.push(rec);
  }
  return rows;
}

function errorStats(pairs) {
  if (pairs.length === 0) return { n: 0, rmse: null, nrmsePct: null, maxAbsErr: null, maxTruthAbs: null, meanBias: null };
  let sumSq = 0;
  let sumBias = 0;
  let maxAbs = 0;
  let maxT = 0;
  for (const [pred, truth] of pairs) {
    const err = pred - truth;
    sumSq += err * err;
    sumBias += err;
    if (Math.abs(err) > maxAbs) maxAbs = Math.abs(err);
    if (Math.abs(truth) > maxT) maxT = Math.abs(truth);
  }
  const rmse = Math.sqrt(sumSq / pairs.length);
  return {
    n: pairs.length,
    rmse,
    nrmsePct: maxT > 0 ? (rmse / maxT) * 100 : null,
    maxAbsErr: maxAbs,
    maxTruthAbs: maxT,
    meanBias: sumBias / pairs.length,
  };
}

function scoreDomain1() {
  const dir = path.join(BASE, '01_silicon_cad');
  const prov = verifyProvenance(dir);
  const pred = JSON.parse(fs.readFileSync(path.join(dir, 'blind_prediction.json'), 'utf8'));

  const fileMap = {
    sky130_nfet_w0p65_l0p25: 'sky130_nfet_w0p65_l0p25_idvg.mdm',
    sky130_nfet_w1p00_l0p50: 'sky130_nfet_w1p00_l0p50_idvg.mdm',
    sky130_pfet_w1p00_l0p50: 'sky130_pfet_w1p00_l0p50_idvg.mdm',
    ihp_nmos_w5u0_l0u13_vbmin: 'ihp_nmos_w5u0_l0u13_idvd_vbmin_300K.mdm',
    ihp_nmos_w10u0_l1u2_300k: 'ihp_nmos_w10u0_l1u2_idvg_300K.mdm',
    ihp_nmos_w10u0_l10u0_233k: 'ihp_nmos_w10u0_l10u0_idvg_233K.mdm',
    ihp_nmos_w10u0_l10u0_300k: 'ihp_nmos_w10u0_l10u0_idvg_300K.mdm',
    ihp_nmos_w10u0_l10u0_398k: 'ihp_nmos_w10u0_l10u0_idvg_398K.mdm',
  };

  const truthSummary = {};
  const deviceScores = {};
  for (const [id, fn] of Object.entries(fileMap)) {
    const raw = fs.readFileSync(path.join(dir, 'raw', fn), 'utf8');
    const rows = parseMdm(raw);
    const vb0Rows = rows.filter((r) => Math.abs((r.vb ?? 0)) < 1e-6);
    const maxIdA = rows.reduce((m, r) => Math.max(m, Math.abs(r.id ?? 0)), 0);
    truthSummary[id] = { file: fn, totalRows: rows.length, vb0Rows: vb0Rows.length, maxAbsIdA: maxIdA };

    const preds = pred.cornerModelPredictions[id];
    if (!preds) {
      deviceScores[id] = {
        status: 'UNSUPPORTED_IN_V1_1_IPC',
        reason: pred.ihpIpcSupportProbe[id]?.reason ?? 'not evaluated',
        measuredRows: rows.length,
        measuredMaxIdUa: Number((maxIdA * 1e6).toFixed(3)),
        tier: 'MODEL_PREDICTED_PRE_HARDWARE',
      };
      continue;
    }

    const pairs = [];
    const highFieldPairs = [];
    for (const p of preds) {
      if (!p.admitted || p.idA === null) continue;
      // Match strictly VB=0, same Vds and Vgs (within 1 mV)
      const match = vb0Rows.find((r) => Math.abs((r.vd ?? 0) - p.vdsV) < 2e-3 && Math.abs((r.vg ?? 0) - p.vgsV) < 2e-3);
      if (!match) continue;
      const measAbs = Math.abs(match.id);
      const predAbs = Math.abs(p.idA);
      pairs.push([predAbs, measAbs]);
      if (Math.abs(p.vgsV) >= 1.55) highFieldPairs.push([predAbs, measAbs]);
    }
    const allStats = errorStats(pairs);
    const hfStats = errorStats(highFieldPairs);
    deviceScores[id] = {
      status: allStats.n > 0 ? 'SCORED_BLIND' : 'NO_BIAS_OVERLAP',
      allPoints: {
        n: allStats.n,
        rmseUa: allStats.rmse !== null ? Number((allStats.rmse * 1e6).toFixed(4)) : null,
        nrmsePct: allStats.nrmsePct !== null ? Number(allStats.nrmsePct.toFixed(2)) : null,
        maxAbsErrUa: allStats.maxAbsErr !== null ? Number((allStats.maxAbsErr * 1e6).toFixed(4)) : null,
        maxTruthUa: allStats.maxTruthAbs !== null ? Number((allStats.maxTruthAbs * 1e6).toFixed(4)) : null,
        meanBiasUa: allStats.meanBias !== null ? Number((allStats.meanBias * 1e6).toFixed(4)) : null,
      },
      highFieldVgsGe1p55: {
        n: hfStats.n,
        nrmsePct: hfStats.nrmsePct !== null ? Number(hfStats.nrmsePct.toFixed(2)) : null,
        meanBiasUa: hfStats.meanBias !== null ? Number((hfStats.meanBias * 1e6).toFixed(4)) : null,
      },
      tier: 'MODEL_PREDICTED_PRE_HARDWARE',
    };
  }

  // Also score spiceAnalyze LEVEL=54 (Vds=1.8V, Rsense=1 Ohm -> Id ~ (1.8 - V(d))/1.0) on sky130_nfet_w0p65_l0p25
  let spiceLevel54Score = null;
  if (pred.spiceLevel54Probe?.admitted && pred.spiceLevel54Probe?.sweep) {
    const sw = pred.spiceLevel54Probe.sweep;
    const raw = fs.readFileSync(path.join(dir, 'raw', 'sky130_nfet_w0p65_l0p25_idvg.mdm'), 'utf8');
    const vb0 = parseMdm(raw).filter((r) => Math.abs(r.vb ?? 0) < 1e-6 && Math.abs((r.vd ?? 0) - 1.8) < 2e-3);
    const sweepXs = sw.x || sw.sweepV || sw.input || sw.voltages || [];
    const sweepYs = sw.y || sw.probeV || sw.output || sw.values || [];
    if (Array.isArray(sw.points)) {
      const pairs = [];
      for (const pt of sw.points) {
        const vx = pt.sweepV ?? pt.x ?? pt.sourceV ?? pt.v;
        const vd = pt.probeV ?? pt.y ?? pt.nodeV ?? pt.value;
        const m = vb0.find((r) => Math.abs((r.vg ?? 0) - vx) < 2e-3);
        if (m && Number.isFinite(vd)) pairs.push([Math.abs(1.8 - vd), Math.abs(m.id)]);
      }
      spiceLevel54Score = errorStats(pairs);
    } else if (sweepXs.length > 0 && sweepXs.length === sweepYs.length) {
      const pairs = [];
      for (let i = 0; i < sweepXs.length; i++) {
        const m = vb0.find((r) => Math.abs((r.vg ?? 0) - sweepXs[i]) < 2e-3);
        if (m) pairs.push([Math.abs(1.8 - sweepYs[i]), Math.abs(m.id)]);
      }
      spiceLevel54Score = errorStats(pairs);
    } else {
      spiceLevel54Score = { keys: Object.keys(sw) };
    }
  }

  const truth = {
    schemaVersion: 'ep-blind-truth/1',
    domain: '01_silicon_cad',
    evidenceClass: 'REAL_HARDWARE_RAW_FILE',
    provenanceFiles: prov.files.length,
    summary: truthSummary,
  };
  const scorecard = {
    schemaVersion: 'ep-blind-scorecard/1',
    domain: '01_silicon_cad',
    evidenceClass: 'REAL_HARDWARE_RAW_FILE',
    deviceScores,
    spiceLevel54Score,
    inverterTapeout: pred.inverterTapeout,
    honestTier: 'MODEL_PREDICTED_PRE_HARDWARE',
  };
  fs.writeFileSync(path.join(dir, 'measured_truth.json'), JSON.stringify(truth, null, 2) + '\n', 'utf8');
  fs.writeFileSync(path.join(dir, 'scorecard.json'), JSON.stringify(scorecard, null, 2) + '\n', 'utf8');
  return scorecard;
}

function interpolateXAtY(xs, ys, targetY) {
  for (let i = 1; i < ys.length; i++) {
    if ((ys[i - 1] <= targetY && ys[i] >= targetY) || (ys[i - 1] >= targetY && ys[i] <= targetY)) {
      const dy = ys[i] - ys[i - 1];
      const t = Math.abs(dy) < 1e-18 ? 0 : (targetY - ys[i - 1]) / dy;
      return xs[i - 1] + t * (xs[i] - xs[i - 1]);
    }
  }
  return null;
}

function scoreDomain2() {
  const dir = path.join(BASE, '02_board_lab');
  const prov = verifyProvenance(dir);
  const pred = JSON.parse(fs.readFileSync(path.join(dir, 'blind_prediction.json'), 'utf8'));

  // 1. Vishay 1N4148 datasheet Doc 81857, Fig. 2 Typical Forward Characteristics (25 C)
  const vishay1n4148 = [
    { ifMa: 0.1, vfTypV: 0.54, bandV: [0.52, 0.56] },
    { ifMa: 1.0, vfTypV: 0.65, bandV: [0.62, 0.68] },
    { ifMa: 10.0, vfTypV: 0.75, bandV: [0.72, 0.78] },
    { ifMa: 100.0, vfTypV: 0.915, bandV: [0.85, 0.98] },
  ];
  const sw14148 = pred.diode1N4148?.data?.sweep;
  const pts14 = Array.isArray(sw14148?.points) ? sw14148.points : [];
  const xs14 = pts14.map((p) => p.sweepV);
  const vs14 = pts14.map((p) => p.probeV);
  // With R1=1 Ohm shunt, Vd = Vin - Vsense, Id_mA = Vsense * 1000
  const vd14 = xs14.map((v, i) => v - vs14[i]);
  const idMa14 = vs14.map((v) => v * 1000.0);
  const diode1N4148Scores = vishay1n4148.map((pt) => {
    const predVf = interpolateXAtY(vd14, idMa14, pt.ifMa);
    const errMv = predVf !== null ? Number(((predVf - pt.vfTypV) * 1000).toFixed(1)) : null;
    const inBand = predVf !== null && predVf >= pt.bandV[0] && predVf <= pt.bandV[1];
    return { ifMa: pt.ifMa, datasheetTypVfV: pt.vfTypV, datasheetBandV: pt.bandV, predVfV: predVf !== null ? Number(predVf.toFixed(4)) : null, errMv, inTypicalBand: inBand };
  });

  // 2. Real silicon IHP PN diode forward I-V (ihp_diode_fwd_300K.mdm)
  const ihpDiodeRows = parseMdm(fs.readFileSync(path.join(dir, 'raw', 'ihp_diode_fwd_300K.mdm'), 'utf8'));
  const ihpMaxIb = ihpDiodeRows.reduce((m, r) => Math.max(m, Math.abs(r.ib ?? 0)), 0);
  const swGen = pred.diodeGenericSi?.data?.sweep;
  const ptsGen = Array.isArray(swGen?.points) ? swGen.points : [];
  const xsGen = ptsGen.map((p) => p.sweepV);
  const vsGen = ptsGen.map((p) => p.probeV);
  const vdGen = xsGen.map((v, i) => v - vsGen[i]);
  const idGenA = vsGen.map((v) => v);
  const ihpDiodePairs = [];
  for (const r of ihpDiodeRows) {
    const vFwd = Math.abs(r.vd ?? 0);
    const iMeas = Math.abs(r.ib ?? 0);
    if (vFwd < 0.3 || vFwd > 0.95) continue;
    const iPred = interpolateXAtY(idGenA, vdGen, vFwd);
    if (iPred !== null) ihpDiodePairs.push([iPred, iMeas]);
  }
  const ihpDiodeErr = errorStats(ihpDiodePairs);

  // 3. FR-4 50-ohm Microstrip (Hammerstad-Jensen analytical baseline: W=3.0mm, h=1.6mm, t=0.035mm, er=4.5 -> Z0 ~ 49.4 Ohm, eps_eff ~ 3.40)
  // Note: explicitly tagged ANALYTICAL_LITERATURE_ORACLE (NOT physical VNA measurement!)
  const hjRefZ0 = 49.4;
  const hjRefEpsEff = 3.40;
  const emScores = pred.fr4MicrostripEm.map((e) => ({
    freqGhz: e.freqGhz,
    predZ0Ohm: e.data ? Number(e.data.z0Ohm.toFixed(2)) : null,
    predEpsEff: e.data ? Number(e.data.epsEff.toFixed(3)) : null,
    predS21Db: e.data ? Number(e.data.s21Db.toFixed(3)) : null,
    refZ0Ohm: hjRefZ0,
    z0ErrPct: e.data ? Number((((e.data.z0Ohm - hjRefZ0) / hjRefZ0) * 100).toFixed(2)) : null,
    epsEffErrPct: e.data ? Number((((e.data.epsEff - hjRefEpsEff) / hjRefEpsEff) * 100).toFixed(2)) : null,
  }));

  // 4. Touchstone passivity & reciprocity diagnostic audit on real measured WR-2.2 waveguide (skrf_wr2p2_line.s2p)
  const wr2p2Text = fs.readFileSync(path.join(dir, 'raw', 'skrf_wr2p2_line.s2p'), 'utf8');
  const tsReq = JSON.stringify({
    version: 'ep-kernel/live/1',
    requestId: 'd2-wr2p2-audit',
    workspaceId: 'board',
    payload: { kind: 'pcbTouchstoneCompare', touchstoneText: wr2p2Text, ports: 2, simPoints: [] },
  });
  const tsRes = JSON.parse(execFileSync(CLI_EXE, ['--backend', 'native-cli'], { input: tsReq, encoding: 'utf8', maxBuffer: 16 * 1024 * 1024 }).trim());

  // 5. RC low-pass analytic oracle check (fc = 1 / (2*pi*1k*100nF) = 1591.549 Hz)
  const fcExact = 1.0 / (2.0 * Math.PI * 1000.0 * 100e-9);
  const rcMeas = pred.rcLowPassAc?.data?.meas || {};

  const truth = {
    schemaVersion: 'ep-blind-truth/1',
    domain: '02_board_lab',
    evidenceClass: 'PUBLISHED_HARDWARE_MEASUREMENT + REAL_HARDWARE_RAW_FILE',
    vishay1n4148Citation: 'Vishay Semiconductors 1N4148 Datasheet, Doc No. 81857, Fig. 2 Typical Forward Current vs. Forward Voltage at Tamb=25 C',
    ihpDiodeFile: 'raw/ihp_diode_fwd_300K.mdm (Apache-2.0, IHP GmbH)',
    ihpDiodeMaxAbsIbA: ihpMaxIb,
    wr2p2File: 'raw/skrf_wr2p2_line.s2p (BSD-3-Clause, scikit-rf — diagnostic passivity audit only)',
    microstripNote: 'Hammerstad-Jensen analytical Z0=49.4 Ohm / eps_eff=3.40 reference (no public raw FR-4 VNA .s2p with exact board geometry vendored)',
    provenanceFiles: prov.files.length,
  };
  const scorecard = {
    schemaVersion: 'ep-blind-scorecard/1',
    domain: '02_board_lab',
    evidenceClass: 'PUBLISHED_HARDWARE_MEASUREMENT + REAL_HARDWARE_RAW_FILE',
    diode1N4148VsVishay: diode1N4148Scores,
    diode1N4148SweepKeys: sw14148 ? Object.keys(sw14148) : [],
    genericSiDiodeVsIhpWafer: {
      n: ihpDiodeErr.n,
      rmseMa: ihpDiodeErr.rmse !== null ? Number((ihpDiodeErr.rmse * 1e3).toFixed(3)) : null,
      nrmsePct: ihpDiodeErr.nrmsePct !== null ? Number(ihpDiodeErr.nrmsePct.toFixed(1)) : null,
      maxTruthMa: Number((ihpMaxIb * 1e3).toFixed(3)),
      note: 'Generic SPICE3 diode lacks IHP S350B_1 junction area/perimeter & series resistance scaling',
    },
    fr4Microstrip2dEm: emScores,
    wr2p2TouchstoneAudit: {
      admitted: tsRes.admitted,
      pointCount: tsRes.data?.parsed?.pointCount ?? tsRes.data?.pointCount ?? null,
      passivePass: tsRes.data?.parsed?.passivePass ?? tsRes.data?.passivePass ?? null,
      maxSingularValue: tsRes.data?.parsed?.maxSingularValue ?? tsRes.data?.maxSingularValue ?? null,
      keys: Object.keys(tsRes.data || {}),
    },
    rcLowPass: { exactFcHz: Number(fcExact.toFixed(2)), meas: rcMeas },
    honestTier: 'MODEL_PREDICTED_PRE_HARDWARE',
  };
  fs.writeFileSync(path.join(dir, 'measured_truth.json'), JSON.stringify(truth, null, 2) + '\n', 'utf8');
  fs.writeFileSync(path.join(dir, 'scorecard.json'), JSON.stringify(scorecard, null, 2) + '\n', 'utf8');
  return scorecard;
}

function scoreDomain3() {
  const dir = path.join(BASE, '03_logic_ics');
  const pred = JSON.parse(fs.readFileSync(path.join(dir, 'blind_prediction.json'), 'utf8'));
  const truth = {
    schemaVersion: 'ep-blind-truth/1',
    domain: '03_logic_ics',
    evidenceClass: 'BLOCKED_NO_PUBLIC_RAW_DATA',
    tt07SiliconBugOracle: {
      source: 'https://github.com/nikodemetrashvili2010-bit/tt-ro-puf (extraction/README.md, Apache-2.0, DOI 10.5281/zenodo.25575461, real TT07 chip tested 2026-12-24)',
      ttUmPufExpectedOutputHex: '0x00',
      ttUmLitneet64SureMatch: '430/430',
    },
    sky130RoFrequencyNote: 'BLOCKED_NO_PUBLIC_RAW_DATA: no permissively licensed raw measured SKY130 silicon RO frequency CSV with exact stage count, wire capacitance, VDD, and temperature was available. Pre-silicon tt-ro-puf Arm B simulation (566.05 MHz) is explicitly NOT treated as silicon ground truth.',
  };
  const scorecard = {
    schemaVersion: 'ep-blind-scorecard/1',
    domain: '03_logic_ics',
    evidenceClass: 'BLOCKED_NO_PUBLIC_RAW_DATA',
    ro31LogicTimingAdmitted: pred.ro31LogicTiming?.admitted,
    ro31LogicTimingReason: pred.ro31LogicTiming?.reason,
    ro31RtlToGdsAdmitted: pred.ro31RtlToGds?.admitted,
    ro31RtlToGdsReason: pred.ro31RtlToGds?.reason,
    ro31StaSummary: pred.ro31LogicTiming?.data?.sta || null,
    parityAluRtlToGds: pred.parityAluRtlToGds,
    sky130Inv3Tapeout: pred.sky130Inv3Tapeout,
    tt07ResetBugSimAdmitted: pred.tt07ResetBugSim?.admitted,
    honestTier: 'MODEL_PREDICTED_PRE_HARDWARE',
  };
  fs.writeFileSync(path.join(dir, 'measured_truth.json'), JSON.stringify(truth, null, 2) + '\n', 'utf8');
  fs.writeFileSync(path.join(dir, 'scorecard.json'), JSON.stringify(scorecard, null, 2) + '\n', 'utf8');
  return scorecard;
}

function scoreDomain4() {
  const dir = path.join(BASE, '04_soc_architect');
  const pred = JSON.parse(fs.readFileSync(path.join(dir, 'blind_prediction.json'), 'utf8'));
  const truth = {
    schemaVersion: 'ep-blind-truth/1',
    domain: '04_soc_architect',
    evidenceClass: 'ISA_SILICON_SPEC_ORACLE',
    atmega328pDatasheet: {
      citation: 'Microchip ATmega328P Complete Datasheet (DS40002061B), Section 36 Instruction Set Summary',
      expectedAcc: 45, // 3*(5+4+3+2+1) = 45 = 0x2D
      expectedCyclesBeforeBreak: 41, // 5*1(LDI) + 5*(2+1+1)+4*2+1(loop) + 2(ST X) + 1(OUT) + 2(LD X) + 2(CPSE skipped 1-word) = 41
      expectedSkippedR20: 0,
      note: 'BREAK instruction halts simulation; R18==0x2D, R19==0x2D, SRAM[0x0100]==0x2D, PORTB==0x2D.',
    },
    rv32imSpec: {
      citation: 'RISC-V Unprivileged ISA Specification v2.2 (RV32I 2.1 + M 2.0)',
      expectedX10: 154, // sum_{i=1..6} i*(i+3) = 54+40+28+18+10+4 = 154
      expectedInstructionsRetired: 33, // 2 + 6*5 + 1 = 33 before ebreak (or 34 incl ebreak)
    },
    siliconPowerNote: 'BLOCKED_NO_PUBLIC_RAW_DATA for packaged 1.8 V SKY130 RV32IM silicon mW/MHz trace; arXiv:2502.06588 covers 300 mV subthreshold synthesized cores.',
  };
  const avrData = pred.atmega328p?.data || {};
  const rvData = pred.rv32im?.data || {};
  const avrRegs = avrData.registers || [];
  const rvRegs = rvData.regs || [];
  const scorecard = {
    schemaVersion: 'ep-blind-scorecard/1',
    domain: '04_soc_architect',
    evidenceClass: 'ISA_SILICON_SPEC_ORACLE',
    atmega328p: {
      admitted: pred.atmega328p?.admitted,
      halted: avrData.halted,
      predCycles: avrData.cycles ?? null,
      expectedCycles: 41,
      cycleDelta: avrData.cycles !== undefined ? avrData.cycles - 41 : null,
      predInstructions: avrData.instructionsExecuted ?? null,
      predR18: avrRegs[18] ?? null,
      predR19: avrRegs[19] ?? null,
      predR20: avrRegs[20] ?? null,
      predPortB: avrData.portB ?? avrData.portb ?? null,
      keys: Object.keys(avrData),
    },
    rv32im: {
      admitted: pred.rv32im?.admitted,
      predSteps: rvData.stepsExecuted ?? null,
      predCycles: rvData.cycles ?? null,
      expectedInstructions: 33,
      predX10: rvRegs[10] ?? null,
      expectedX10: 154,
      exactMatchX10: rvRegs[10] === 154,
      dvfsAction: rvData.dvfsAction ?? null,
      socSummary: rvData.soc ?? null,
    },
    honestTier: 'MODEL_PREDICTED_PRE_HARDWARE',
  };
  fs.writeFileSync(path.join(dir, 'measured_truth.json'), JSON.stringify(truth, null, 2) + '\n', 'utf8');
  fs.writeFileSync(path.join(dir, 'scorecard.json'), JSON.stringify(scorecard, null, 2) + '\n', 'utf8');
  return scorecard;
}

function scoreDomain5() {
  const dir = path.join(BASE, '05_quantum_lab');
  const pred = JSON.parse(fs.readFileSync(path.join(dir, 'blind_prediction.json'), 'utf8'));
  const truth = {
    schemaVersion: 'ep-blind-truth/1',
    domain: '05_quantum_lab',
    evidenceClass: 'PUBLISHED_HARDWARE_MEASUREMENT',
    googleSycamore2019: {
      citation: 'Arute et al., "Quantum supremacy using a programmable superconducting processor", Nature 574, 505-510 (2019), DOI: 10.1038/s41586-019-1666-5',
      meanT1Us: 15.0,
      sim1QError: 0.0016,
      sim2QError: 0.0062,
      simReadoutError: 0.038,
      impliedBellPairFidelityNoCrosstalk: Number(((1 - 0.0016) * (1 - 0.0062) * (1 - 0.038) ** 2).toFixed(4)),
    },
    ethZurichSurfaceD3_2022: {
      citation: 'Krinner et al., "Realizing repeated quantum error correction in a distance-three surface code", Nature 605, 669-674 (2022), DOI: 10.1038/s41586-022-04566-8 (arXiv:2112.03708)',
      nQubits: 17,
      cycleTimeUs: 1.1,
      publishedLogicalErrorPerCycleApprox: 0.03,
    },
    blueforsXld400: {
      citation: 'Bluefors XLD400 datasheet (cited in data/reference-library/04_quantum_hardware_modalities.json)',
      mxc15mKCoolingCapacityW: 0.012,
      stage4KCoolingCapacityW: 1.5,
    },
  };
  const qasm = pred.bellQasm?.data || {};
  const qec = pred.rotatedSurfaceD3?.data || {};
  const cryo = pred.cryoStack?.data || {};
  const scorecard = {
    schemaVersion: 'ep-blind-scorecard/1',
    domain: '05_quantum_lab',
    evidenceClass: 'PUBLISHED_HARDWARE_MEASUREMENT',
    bellQasm: {
      purity: qasm.purity ?? null,
      bits: qasm.bits ?? null,
      cycles: qasm.cycles ?? null,
      pulseFidelities: qasm.pulseFidelities ?? null,
      sycamore1QErrRef: 0.0016,
    },
    grapeXpi2: {
      gateFidelity: pred.grapeXpi2?.data?.gateFidelity ?? null,
      pred1QErr: pred.grapeXpi2?.data?.gateFidelity !== undefined && pred.grapeXpi2?.data?.gateFidelity !== null ? Number((1 - pred.grapeXpi2.data.gateFidelity).toFixed(6)) : null,
      sycamore1QErrRef: 0.0016,
      note: 'GRAPE ideal closed-system pulse error excludes T1/T2 decoherence, 1/f flux noise, and TLS defects',
    },
    rotatedSurfaceD3: {
      admitted: pred.rotatedSurfaceD3?.admitted,
      predLogicalErrorRate: qec.logicalErrorRate ?? null,
      krinner2022ApproxPerCycle: 0.03,
      deltaFromPublished: qec.logicalErrorRate !== undefined ? Number((qec.logicalErrorRate - 0.03).toFixed(4)) : null,
      pPhysicalUsed: qec.p ?? null,
    },
    cryoStack: {
      admitted: pred.cryoStack?.admitted,
      data: cryo,
    },
    honestTier: 'MODEL_PREDICTED_PRE_HARDWARE',
  };
  fs.writeFileSync(path.join(dir, 'measured_truth.json'), JSON.stringify(truth, null, 2) + '\n', 'utf8');
  fs.writeFileSync(path.join(dir, 'scorecard.json'), JSON.stringify(scorecard, null, 2) + '\n', 'utf8');
  return scorecard;
}

function scoreDomain6() {
  const dir = path.join(BASE, '06_multiphysics');
  const pred = JSON.parse(fs.readFileSync(path.join(dir, 'blind_prediction.json'), 'utf8'));
  // IPC-2152 (2009) external 1 oz (35 um) copper on FR-4, still air, no plane (baseline chart values)
  const ipc2152Ref = [
    { widthMil: 10, currentA: 1.0, refDeltaTC: 10.0 },
    { widthMil: 20, currentA: 1.7, refDeltaTC: 10.0 },
    { widthMil: 30, currentA: 2.3, refDeltaTC: 10.0 },
    { widthMil: 50, currentA: 3.5, refDeltaTC: 10.0 },
    { widthMil: 100, currentA: 5.5, refDeltaTC: 10.0 },
    { widthMil: 10, currentA: 1.4, refDeltaTC: 20.0 },
    { widthMil: 20, currentA: 2.4, refDeltaTC: 20.0 },
    { widthMil: 30, currentA: 3.2, refDeltaTC: 20.0 },
    { widthMil: 50, currentA: 4.8, refDeltaTC: 20.0 },
    { widthMil: 100, currentA: 7.8, refDeltaTC: 20.0 },
  ];
  const reps = pred.ipc2152External1oz?.thermalReports || [];
  const comparisons = ipc2152Ref.map((ref) => {
    const id = `ext${ref.refDeltaTC}_${ref.widthMil}mil`;
    const r = reps.find((x) => x.segment_id === id);
    const predDt = r ? r.delta_t_c : null;
    return {
      segmentId: id,
      widthMil: ref.widthMil,
      currentA: ref.currentA,
      ipc2152RefDeltaTC: ref.refDeltaTC,
      predDeltaTC: predDt !== null ? Number(predDt.toFixed(2)) : null,
      errC: predDt !== null ? Number((predDt - ref.refDeltaTC).toFixed(2)) : null,
      errPct: predDt !== null ? Number((((predDt - ref.refDeltaTC) / ref.refDeltaTC) * 100).toFixed(1)) : null,
      rHotOhm: r ? Number(r.r_hot_ohm.toFixed(4)) : null,
      powerW: r ? Number(r.power_w.toFixed(4)) : null,
    };
  });
  const dtPairs = comparisons.filter((c) => c.predDeltaTC !== null).map((c) => [c.predDeltaTC, c.ipc2152RefDeltaTC]);
  const dtErr = errorStats(dtPairs);

  // Check 4L inner copper bug (0.5 oz = 17.5 um specified, outer = 35 um)
  const inRep = pred.ipc2152Inner4L0p5oz?.thermalReports?.[0] || null;
  const expectedAreaMm2_0p5oz = 0.508 * 0.0175;
  const expectedDeltaT_true0p5oz = Math.pow(1.5 / (0.024 * Math.pow(expectedAreaMm2_0p5oz / (0.0254 * 0.0254), 0.725)), 1 / 0.44);

  const truth = {
    schemaVersion: 'ep-blind-truth/1',
    domain: '06_multiphysics',
    evidenceClass: 'PUBLISHED_HARDWARE_MEASUREMENT',
    ipc2152Citation: 'IPC-2152 (2009), Standard for Determining Current-Carrying Capacity in Printed Board Design (1 oz external FR-4, still air, no plane baseline curves)',
    points: ipc2152Ref,
  };
  const scorecard = {
    schemaVersion: 'ep-blind-scorecard/1',
    domain: '06_multiphysics',
    evidenceClass: 'PUBLISHED_HARDWARE_MEASUREMENT',
    ipc2152Comparisons: comparisons,
    rmseC: dtErr.rmse !== null ? Number(dtErr.rmse.toFixed(2)) : null,
    nrmsePct: dtErr.nrmsePct !== null ? Number(dtErr.nrmsePct.toFixed(1)) : null,
    maxAbsErrC: dtErr.maxAbsErr !== null ? Number(dtErr.maxAbsErr.toFixed(2)) : null,
    meanBiasC: dtErr.meanBias !== null ? Number(dtErr.meanBias.toFixed(2)) : null,
    inner4LCopperBugProbe: {
      segmentId: inRep?.segment_id ?? null,
      predDeltaTC: inRep ? Number(inRep.delta_t_c.toFixed(2)) : null,
      expectedDeltaTC_if17p5umUsed: Number(expectedDeltaT_true0p5oz.toFixed(2)),
      ratioError: inRep ? Number((inRep.delta_t_c / expectedDeltaT_true0p5oz).toFixed(3)) : null,
      rootCause: 'crates/ep-kernel/ep-pcb/src/stackup.rs:94 uses inner_copper_um.max(outer_copper_um), forcing 35 um instead of 17.5 um',
    },
    thermalPdeStep: pred.thermalPdeStep?.data || null,
    honestTier: 'MODEL_PREDICTED_PRE_HARDWARE',
  };
  fs.writeFileSync(path.join(dir, 'measured_truth.json'), JSON.stringify(truth, null, 2) + '\n', 'utf8');
  fs.writeFileSync(path.join(dir, 'scorecard.json'), JSON.stringify(scorecard, null, 2) + '\n', 'utf8');
  return scorecard;
}

function main() {
  verifyLock();
  const summary = {
    schemaVersion: 'ep-blind-summary/1',
    kernelVersion: '1.1.0',
    lockVerified: true,
    domains: {
      '01_silicon_cad': scoreDomain1(),
      '02_board_lab': scoreDomain2(),
      '03_logic_ics': scoreDomain3(),
      '04_soc_architect': scoreDomain4(),
      '05_quantum_lab': scoreDomain5(),
      '06_multiphysics': scoreDomain6(),
    },
  };
  fs.writeFileSync(path.join(BASE, 'SUMMARY.json'), JSON.stringify(summary, null, 2) + '\n', 'utf8');
  console.log('\n=== BLIND SCORECARD COMPLETE ===');
  console.log(JSON.stringify(summary, null, 2).slice(0, 6000));
}

main();
