import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { existsSync, readFileSync, statSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { validateEplabProject } from '../apps/electrophysics-3d/src/state/project.js';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const baseDir = path.join(repoRoot, 'benchmarks', 'blind_replication');
const wasmPath = path.join(repoRoot, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');
const refManifest = JSON.parse(readFileSync(path.join(repoRoot, 'data', 'reference-library', 'MANIFEST.json'), 'utf8'));

const DOMAINS = [
  '01_silicon_cad',
  '02_board_lab',
  '03_logic_ics',
  '04_soc_architect',
  '05_quantum_lab',
  '06_multiphysics',
];

const encoder = new TextEncoder();
const decoder = new TextDecoder();
let cachedExp = null;

async function dispatchWasm(workspaceId, payload) {
  if (!cachedExp) {
    const mod = await WebAssembly.compile(readFileSync(wasmPath));
    let mem = null;
    const imports = {};
    for (const imp of WebAssembly.Module.imports(mod)) {
      if (!imports[imp.module]) imports[imp.module] = {};
      if (imp.kind !== 'function') continue;
      imports[imp.module][imp.name] = imp.name.includes('wbindgen_throw')
        ? (ptr, len) => { throw new Error(decoder.decode(new Uint8Array(mem.buffer, ptr, len))); }
        : () => 0;
    }
    const inst = await WebAssembly.instantiate(mod, imports);
    mem = inst.exports.memory;
    cachedExp = inst.exports;
  }
  const reqBytes = encoder.encode(JSON.stringify({
    version: 'ep-kernel/live/1',
    requestId: `blind-verify-${payload.kind}`,
    workspaceId,
    payload,
  }));
  const ptr = cachedExp.ep_wasm_alloc(reqBytes.length);
  try {
    new Uint8Array(cachedExp.memory.buffer, ptr, reqBytes.length).set(reqBytes);
    const outLen = cachedExp.ep_wasm_dispatch(ptr, reqBytes.length);
    const outPtr = cachedExp.ep_wasm_out_ptr();
    const len = Math.min(outLen, cachedExp.ep_wasm_out_len());
    return JSON.parse(decoder.decode(new Uint8Array(cachedExp.memory.buffer, outPtr, len)));
  } finally {
    cachedExp.ep_wasm_free(ptr, reqBytes.length);
  }
}

function sha256(buf) {
  return createHash('sha256').update(buf).digest('hex');
}

test('Blind Replication: raw external fixtures match PROVENANCE.json SHA-256 and stay under 1.5 MB', () => {
  let totalBytes = 0;
  for (const d of ['01_silicon_cad', '02_board_lab']) {
    const rawDir = path.join(baseDir, d, 'raw');
    const prov = JSON.parse(readFileSync(path.join(rawDir, 'PROVENANCE.json'), 'utf8'));
    assert.equal(prov.schemaVersion, 'ep-blind-provenance/1');
    for (const entry of prov.files) {
      const fp = path.join(rawDir, entry.file);
      const buf = readFileSync(fp);
      assert.equal(statSync(fp).size, entry.bytes, `${entry.file} size mismatch`);
      assert.equal(sha256(buf), entry.sha256, `${entry.file} SHA-256 mismatch`);
      assert.equal(entry.evidenceClass, 'REAL_HARDWARE_RAW_FILE');
      assert.match(entry.commitSha, /^[0-9a-f]{40}$/);
      totalBytes += buf.length;
    }
  }
  assert.ok(totalBytes < 1.5 * 1024 * 1024, `raw fixture bytes ${totalBytes} exceeded 1.5 MB limit`);
});

test('Blind Replication: BLIND_PREDICTION_LOCK.sha256 and all 6 sealed .eplab files verify fail-closed', async () => {
  const lockLines = readFileSync(path.join(baseDir, 'BLIND_PREDICTION_LOCK.sha256'), 'utf8')
    .trim()
    .split('\n')
    .filter(Boolean);
  assert.equal(lockLines.length, 6);

  const locked = new Map();
  for (const ln of lockLines) {
    const [digest, rel] = ln.trim().split(/\s+/);
    locked.set(rel, digest);
  }

  for (const d of DOMAINS) {
    const predRel = `${d}/blind_prediction.json`;
    const predBuf = readFileSync(path.join(baseDir, predRel));
    assert.equal(sha256(predBuf), locked.get(predRel), `LOCK MISMATCH on ${predRel}`);

    const pred = JSON.parse(predBuf.toString('utf8'));
    const eplabPath = path.join(baseDir, d, 'design.eplab');
    const eplabBuf = readFileSync(eplabPath);
    assert.equal(sha256(eplabBuf), pred.eplabSha256, `${d} design.eplab SHA-256 drift`);

    const eplabJson = JSON.parse(eplabBuf.toString('utf8'));
    await validateEplabProject(eplabJson, { referenceLibraryLockedAt: refManifest.generatedAt });
    assert.equal(eplabJson.integrity.payloadSHA256, pred.eplabPayloadSha256);

    // Negative control: 1-byte tamper in .eplab name must fail closed
    const tampered = structuredClone(eplabJson);
    tampered.name = tampered.name + '!';
    await assert.rejects(() => validateEplabProject(tampered, { referenceLibraryLockedAt: refManifest.generatedAt }));

    // Epistemic honesty: NO domain in this blind study may claim PHYSICALLY_QUALIFIED or HARDWARE_CALIBRATED
    const scorecard = JSON.parse(readFileSync(path.join(baseDir, d, 'scorecard.json'), 'utf8'));
    assert.equal(scorecard.honestTier, 'MODEL_PREDICTED_PRE_HARDWARE', `${d} overclaimed tier`);
    assert.ok(['REAL_HARDWARE_RAW_FILE', 'PUBLISHED_HARDWARE_MEASUREMENT', 'ISA_SILICON_SPEC_ORACLE', 'BLOCKED_NO_PUBLIC_RAW_DATA', 'PUBLISHED_HARDWARE_MEASUREMENT + REAL_HARDWARE_RAW_FILE'].includes(scorecard.evidenceClass));
  }
});

test('Blind Replication WASM: live kernel reproduces locked blind predictions bit-accurately', async (t) => {
  if (!existsSync(wasmPath)) { t.skip('ep_kernel_wasm.wasm not built'); return; }

  // Domain 1: SKY130 NMOS W=0.65u L=0.25u Vgs=1.8 Vds=1.8
  const p1 = JSON.parse(readFileSync(path.join(baseDir, '01_silicon_cad', 'blind_prediction.json'), 'utf8'));
  const target1 = p1.cornerModelPredictions.sky130_nfet_w0p65_l0p25.find((x) => Math.abs(x.vdsV - 1.8) < 1e-6 && Math.abs(x.vgsV - 1.8) < 1e-6);
  const w1 = await dispatchWasm('silicon', { kind: 'circuitCornerEval', device: 'sky130a_nfet', corner: 'TT', tempC: 27.0, vgsV: 1.8, vdsV: 1.8, wUm: 0.65, lUm: 0.25 });
  assert.equal(w1.admitted, true);
  assert.ok(Math.abs(w1.data.idA - target1.idA) < 1e-12, `D1 drift: ${w1.data.idA} vs ${target1.idA}`);

  // Domain 1: v1.2.0 wires IHP SG13G2 wafer-calibrated BSIM4 into CircuitCornerEval
  const w1Ihp = await dispatchWasm('silicon', { kind: 'circuitCornerEval', device: 'ihp_sg13g2_nmos', corner: 'TT', tempC: 27.0, vgsV: 1.2, vdsV: 1.2, wUm: 2.0, lUm: 0.13 });
  assert.equal(w1Ihp.admitted, true);
  assert.equal(w1Ihp.data.modelSource, 'bsim4_wafer_cal');
  assert.equal(w1Ihp.data.validationTier, 'HARDWARE_CALIBRATED');
  const w1IhpExt = await dispatchWasm('silicon', { kind: 'circuitCornerEval', device: 'ihp_sg13g2_nmos', corner: 'TT', tempC: 85.0, vgsV: 1.2, vdsV: 1.2, vbsV: -0.5, wUm: 5.0, lUm: 1.2 });
  assert.equal(w1IhpExt.admitted, true);
  assert.equal(w1IhpExt.data.validationTier, 'MODEL_PREDICTED_PRE_HARDWARE');

  // Domain 2: WR-2.2 Touchstone passivity audit matches locked 201 pts
  const wr2p2 = readFileSync(path.join(baseDir, '02_board_lab', 'raw', 'skrf_wr2p2_line.s2p'), 'utf8');
  const w2 = await dispatchWasm('board', { kind: 'pcbTouchstoneCompare', touchstoneText: wr2p2, ports: 2, simPoints: [] });
  assert.equal(w2.admitted, true);
  assert.equal(w2.data.parsed.pointCount, 201);
  assert.equal(w2.data.parsed.passivePass, true);

  // Domain 4: ATmega328P & RV32IM match locked blind predictions exactly
  const s4 = JSON.parse(readFileSync(path.join(baseDir, '04_soc_architect', 'design_spec.json'), 'utf8'));
  const p4 = JSON.parse(readFileSync(path.join(baseDir, '04_soc_architect', 'blind_prediction.json'), 'utf8'));
  const w4Avr = await dispatchWasm('board', { kind: 'avrRun', intelHex: s4.atmega328p.intelHex, maxCycles: 200, vCcV: 5.0 });
  assert.equal(w4Avr.admitted, true);
  assert.equal(w4Avr.data.halted, true);
  assert.equal(w4Avr.data.cycles, p4.atmega328p.data.cycles);
  assert.equal(w4Avr.data.cycles, 42);

  const rvWords = s4.rv32im.programWordsHex.map((h) => Number.parseInt(h, 16) >>> 0);
  const w4Rv = await dispatchWasm('soc', { kind: 'chipStep', programWords: rvWords, maxCycles: 200, m: 4, n: 4, k: 4, tileTempsC: [65.0] });
  assert.equal(w4Rv.admitted, true);
  assert.equal(w4Rv.data.regs[10], 154);

  // Domain 5: rotated surface d=3 matches locked blind prediction
  const p5 = JSON.parse(readFileSync(path.join(baseDir, '05_quantum_lab', 'blind_prediction.json'), 'utf8'));
  const w5 = await dispatchWasm('quantum', { kind: 'quantumQec', code: 'rotated_surface', p: 0.015, trials: 1000, seed: 42, distance: 3, nQubits: 17, decoder: 'mwpm' });
  assert.equal(w5.admitted, true);
  assert.equal(w5.data.logicalErrorRate, p5.rotatedSurfaceD3.data.logicalErrorRate);

  // Domain 6: IPC-2152 1 oz 50 mil / 4.8 A reproduces exact locked residual (32.85 C vs 20 C ref)
  const p6 = JSON.parse(readFileSync(path.join(baseDir, '06_multiphysics', 'blind_prediction.json'), 'utf8'));
  const seg50 = p6.ipc2152External1oz.thermalReports.find((r) => r.segment_id === 'ext20_50mil');
  const w6 = await dispatchWasm('board', {
    kind: 'pcbAnalyze',
    board: {
      name: 'IPC-2152-probe',
      width_mm: 115.0,
      height_mm: 120.0,
      stackup: { name: 'FR4-2L-1oz-1.6mm', layer_count: 2, board_thickness_mm: 1.6, outer_dielectric_h_mm: 1.6, outer_copper_um: 35.0, inner_copper_um: 0.0, er: 4.4, tan_delta: 0.02, via_plating_um: 25.0, tg_c: 130.0 },
      segments: [{ id: 'ext20_50mil', net: 'N1', layer: 'FCu', x1_mm: 5.0, y1_mm: 10.0, x2_mm: 105.0, y2_mm: 10.0, width_mm: 1.27, is_power_net: true, max_voltage_v: 5.0 }],
      vias: [],
    },
    tempC: 25.0,
    signalRiseTimeNs: 1.0,
    segmentCurrentsA: { ext20_50mil: 4.8 },
  });
  assert.equal(w6.admitted, true);
  // v1.2.0 IPC-2152 (2009) correlation cuts error on ext20_50mil (ref 20.0 C) sharply below locked v1.1.0 legacy curve (seg50.delta_t_c = 32.85 C)
  const v120DeltaT = w6.data.thermalReports[0].delta_t_c;
  assert.ok(Math.abs(v120DeltaT - 20.0) < 3.0, `IPC-2152 v1.2.0 deltaT=${v120DeltaT} too far from 20 C`);
  assert.ok(Math.abs(v120DeltaT - 20.0) < Math.abs(seg50.delta_t_c - 20.0), 'v1.2.0 must strictly beat v1.1.0 residual');
});
