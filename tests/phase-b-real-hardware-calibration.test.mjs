import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const wasmPath = path.join(repoRoot, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');
const encoder = new TextEncoder();
const decoder = new TextDecoder();

let cachedExp = null;
async function dispatchWasm(payload) {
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
    requestId: `phase-b-${payload.kind}`,
    workspaceId: 'silicon',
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

test('Phase B: all SKY130, IHP SG13G2, and scikit-rf raw files match PROVENANCE.json SHA-256 with zero dev/holdout overlap', () => {
  const dirs = [
    path.join(repoRoot, 'benchmarks', 'evidence', 'phase_b_silicon', 'raw', 'sky130'),
    path.join(repoRoot, 'benchmarks', 'evidence', 'phase_b_silicon', 'raw', 'ihp_sg13g2'),
    path.join(repoRoot, 'benchmarks', 'evidence', 'phase_b_rf', 'raw'),
  ];
  for (const dir of dirs) {
    const prov = JSON.parse(readFileSync(path.join(dir, 'PROVENANCE.json'), 'utf8'));
    assert.equal(prov.schemaVersion, 'ep-phase-b-provenance/1');
    const devFiles = new Set();
    const holdFiles = new Set();
    for (const f of prov.files) {
      const raw = readFileSync(path.join(dir, f.file));
      assert.equal(raw.length, f.bytes, `${f.file} size mismatch`);
      const actual = createHash('sha256').update(raw).digest('hex');
      assert.equal(actual, f.sha256, `${f.file} SHA-256 mismatch`);
      if (f.split?.startsWith('development')) devFiles.add(f.file);
      if (f.split?.startsWith('holdout')) holdFiles.add(f.file);
    }
    for (const h of holdFiles) {
      assert.equal(devFiles.has(h), false, `DATA_LEAKAGE_OVERLAP: ${h}`);
    }
    assert.match(prov.commitSha, /^[0-9a-f]{40}$/);
    assert.ok(prov.license && prov.repoUrl.startsWith('https://github.com/'));
  }
});

test('Phase B WASM: live siliconWaferCalibration reproduces SKY130/IHP holdout metrics and Touchstone residual engine fails closed', async (t) => {
  if (!existsSync(wasmPath)) { t.skip('ep_kernel_wasm.wasm not built'); return; }

  const cal = await dispatchWasm({ kind: 'siliconWaferCalibration' });
  assert.equal(cal.admitted, true, cal.reason ?? 'siliconWaferCalibration failed');
  assert.equal(cal.data.provenanceVerified, true);
  assert.equal(cal.data.zeroLeakageVerified, true);
  assert.equal(cal.data.unmeasuredUserDesignTier, 'MODEL_PREDICTED_PRE_HARDWARE');
  assert.equal(cal.data.devices.length, 4);

  for (const dev of cal.data.devices) {
    const hold = dev.splits.find((s) => s.split.startsWith('holdout_'));
    assert.ok(hold, `${dev.deviceId} missing holdout split`);
    assert.ok(hold.postNrmsePct < 4.0, `${dev.deviceId} holdout NRMSE ${hold.postNrmsePct}`);
    assert.ok(hold.postRmseA < hold.preRmseA, `${dev.deviceId} did not improve over untuned baseline`);
  }

  const ntwk1 = readFileSync(path.join(repoRoot, 'benchmarks', 'evidence', 'phase_b_rf', 'raw', 'ntwk1.s2p'), 'utf8');
  const cmp = await dispatchWasm({
    kind: 'pcbTouchstoneCompare',
    touchstoneText: ntwk1,
    ports: 2,
    simPoints: [
      { freqMhz: 1000, s11Mag: 0.15, s11Db: -16.5, s21Mag: 0.94, s21Db: -0.54, passiveSum: 0.9061 },
      { freqMhz: 5000, s11Mag: 0.35, s11Db: -9.1, s21Mag: 0.80, s21Db: -1.94, passiveSum: 0.7625 },
      { freqMhz: 10000, s11Mag: 0.80, s11Db: -1.94, s21Mag: 0.52, s21Db: -5.68, passiveSum: 0.9104 },
    ],
  });
  assert.equal(cmp.admitted, true, cmp.reason);
  assert.equal(cmp.data.parsed.passivePass, true);
  assert.ok(cmp.data.overlapPoints >= 80);
  assert.equal(cmp.data.validationTier, 'MODEL_PREDICTED_PRE_HARDWARE');

  // Lowercase '# hz S ma R 50' format (ind.s2p — valid passive inductor sweep)
  const ind = readFileSync(path.join(repoRoot, 'benchmarks', 'evidence', 'phase_b_rf', 'raw', 'ind.s2p'), 'utf8');
  const indRes = await dispatchWasm({ kind: 'pcbTouchstoneCompare', touchstoneText: ind, ports: 2 });
  assert.equal(indRes.admitted, true);
  assert.equal(indRes.data.parsed.passivePass, true);
  assert.equal(indRes.data.parsed.pointCount, 10);
  assert.equal(indRes.data.parsed.format, 'ma');

  // Explicit non-passive negative control (|S21| = 1.25 > 1.0)
  const activeRes = await dispatchWasm({
    kind: 'pcbTouchstoneCompare',
    touchstoneText: '# GHz S RI R 50\n1.0 0.0 0.0 1.25 0.0 1.25 0.0 0.0 0.0',
    ports: 2,
  });
  assert.equal(activeRes.admitted, true);
  assert.equal(activeRes.data.parsed.passivePass, false);

  // Tampered / malformed Touchstone fails closed
  const bad = await dispatchWasm({
    kind: 'pcbTouchstoneCompare',
    touchstoneText: '# GHz S RI R 50\n1.0 NaN 0 1 0 1 0 0 0',
    ports: 2,
  });
  assert.equal(bad.admitted, false);
  assert.match(bad.reason, /non-finite/);
});
