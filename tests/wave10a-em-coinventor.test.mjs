import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { verifyEmOracleDumpSeal } from '../scripts/v4-oracles/track10a-em-oracle.mjs';
import { QPU_PHYSICAL_PRESETS } from '../apps/electrophysics-3d/src/bays/quantum/qpuDesignAndTopologyModel.mjs';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, '..');
const wasmPath = path.join(repoRoot, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');

let cachedWasm = null;
async function loadWasmDispatcher() {
  if (cachedWasm) return cachedWasm;
  const enc = new TextEncoder();
  const dec = new TextDecoder();
  const mod = await WebAssembly.compile(readFileSync(wasmPath));
  let mem = null;
  const imports = {};
  for (const imp of WebAssembly.Module.imports(mod)) {
    if (!imports[imp.module]) imports[imp.module] = {};
    if (imp.kind !== 'function') continue;
    imports[imp.module][imp.name] = imp.name.includes('wbindgen_throw')
      ? (ptr, len) => { throw new Error(dec.decode(new Uint8Array(mem.buffer, ptr, len))); }
      : () => 0;
  }
  const inst = await WebAssembly.instantiate(mod, imports);
  mem = inst.exports.memory;
  const exp = inst.exports;
  assert.ok(
    exp.ep_wasm_alloc && exp.ep_wasm_dispatch && exp.ep_wasm_out_ptr && exp.ep_wasm_out_len && exp.ep_wasm_free && exp.memory,
    'ep_kernel_wasm.wasm must export alloc, dispatch, out_ptr, out_len, free, and memory',
  );

  cachedWasm = (payload, workspaceId = 'quantum') => {
    const reqBytes = enc.encode(JSON.stringify({
      version: 'ep-kernel/live/1',
      requestId: 'wave10a-' + payload.kind,
      workspaceId,
      payload,
    }));
    const ptr = exp.ep_wasm_alloc(reqBytes.length);
    try {
      new Uint8Array(exp.memory.buffer, ptr, reqBytes.length).set(reqBytes);
      const outLen = exp.ep_wasm_dispatch(ptr, reqBytes.length);
      const outPtr = exp.ep_wasm_out_ptr();
      const len = Math.min(outLen, exp.ep_wasm_out_len());
      return JSON.parse(dec.decode(new Uint8Array(exp.memory.buffer, outPtr, len)));
    } finally {
      exp.ep_wasm_free(ptr, reqBytes.length);
    }
  };
  return cachedWasm;
}

test('Wave 10A: verifyEmOracleDumpSeal accepts valid SHA-256 seal and rejects 1-byte tamper fail-closed', () => {
  const payloadObj = {
    stratified2d: { ok: true },
    microstrip50ohm: { ok: true },
    diffMicrostrip: { ok: true },
    transmon3d: { ok: true },
  };
  const payloadJson = JSON.stringify(payloadObj);
  const sha = createHash('sha256').update(Buffer.from(payloadJson, 'utf8')).digest('hex');

  const valid = JSON.stringify({
    schema: 'ep-em-scipy-oracle/1',
    crateName: 'ep-em',
    payloadJson,
    payloadSha256: sha,
  });
  assert.equal(verifyEmOracleDumpSeal(valid).ok, true);

  const tampered = JSON.stringify({
    schema: 'ep-em-scipy-oracle/1',
    crateName: 'ep-em',
    payloadJson: payloadJson.replace('true', 'false'),
    payloadSha256: sha,
  });
  const res = verifyEmOracleDumpSeal(tampered);
  assert.equal(res.ok, false);
  assert.match(res.reason, /SHA-256 tamper/i);

  const badSchema = JSON.stringify({
    schema: 'wrong-schema/0',
    crateName: 'ep-em',
    payloadJson,
    payloadSha256: sha,
  });
  assert.equal(verifyEmOracleDumpSeal(badSchema).ok, false);
});

test('Wave 10A WASM: emFieldSolve extracts 2D microstrip, diff-pair RLGC & 3D transmon Maxwell matrix and refuses bad requests', async (t) => {
  if (!existsSync(wasmPath)) {
    t.skip('ep_kernel_wasm.wasm not present');
    return;
  }
  const call = await loadWasmDispatcher();

  const msResp = call({
    kind: 'emFieldSolve',
    mode: 'tline_2d',
    tline: {
      kind: 'microstrip',
      traceWidthMm: 0.38,
      copperThicknessMm: 0.035,
      substrateHeightMm: 0.2,
      substrateEr: 4.4,
      tanDelta: 0.018,
      lengthMm: 25.0,
      freqGhz: 5.0,
      gridNx: 81,
      gridNy: 55,
    },
  });
  assert.equal(msResp.admitted, true, `microstrip failed: ${msResp.reason}`);
  assert.ok(msResp.data.z0Ohm > 45 && msResp.data.z0Ohm < 53, `unexpected Z0=${msResp.data.z0Ohm}`);
  assert.ok(msResp.data.maxRelResidual < 1e-8);

  const dmResp = call({
    kind: 'emFieldSolve',
    mode: 'tline_2d',
    tline: {
      kind: 'differential_microstrip',
      traceWidthMm: 0.25,
      copperThicknessMm: 0.035,
      substrateHeightMm: 0.2,
      spacingMm: 0.15,
      substrateEr: 4.2,
      gridNx: 65,
      gridNy: 45,
    },
  });
  assert.equal(dmResp.admitted, true, `diff microstrip failed: ${dmResp.reason}`);
  assert.ok(dmResp.data.capMatrixPfPerM[0][1] < 0, 'mutual C12 must be negative');
  assert.ok(dmResp.data.zEvenOhm > dmResp.data.zOddOhm);
  assert.ok(dmResp.data.zDiffOhm > 75 && dmResp.data.zDiffOhm < 125);

  const tmResp = call({
    kind: 'emFieldSolve',
    mode: 'transmon_3d',
    transmon: {
      padWUm: 460,
      padHUm: 190,
      padGapUm: 40,
      substrateEr: 11.7,
      gridNxy: 25,
      gridNz: 15,
    },
  });
  assert.equal(tmResp.admitted, true, `transmon_3d failed: ${tmResp.reason}`);
  assert.equal(tmResp.data.maxwellCapMatrixFf.length, 2);
  assert.ok(
    tmResp.data.cDiffFf > 40 && tmResp.data.cDiffFf < 130,
    `unexpected cDiffFf=${tmResp.data.cDiffFf}`,
  );

  const badResp = call({ kind: 'emFieldSolve', mode: 'unknown_mode' });
  assert.equal(badResp.admitted, false);
});

test('Wave 10A WASM: qpuDesignSim uses 3D Laplace-Poisson EM & topologyCoInventorSim runs physics-in-the-loop NSGA-II', async (t) => {
  if (!existsSync(wasmPath)) {
    t.skip('ep_kernel_wasm.wasm not present');
    return;
  }
  const call = await loadWasmDispatcher();

  const qpuResp = call({
    kind: 'qpuDesignSim',
    ...QPU_PHYSICAL_PRESETS.si_transmon_16line.request,
  });
  assert.equal(qpuResp.admitted, true, `qpuDesignSim failed: ${qpuResp.reason}`);
  assert.equal(qpuResp.data.maxwellCapMatrixFf.length, 2);
  assert.ok(qpuResp.data.emSolverIterations > 0);
  assert.ok(qpuResp.data.emSolverResidual < 1e-5);

  const topoResp = call({
    kind: 'topologyCoInventorSim',
    domain: 'analog_filter_ladder',
    seed: 42,
    generations: 12,
    populationSize: 10,
    targetMetric: 10000,
    maxElements: 6,
  });
  assert.equal(topoResp.admitted, true, `topologyCoInventorSim failed: ${topoResp.reason}`);
  assert.equal(topoResp.data.optimizationAlgorithm, 'NSGA-II (physics-in-the-loop)');
  assert.equal(topoResp.data.physicsSolverUsed, 'ep-circuit::run_spice_ac_bode');
  assert.equal(topoResp.data.bestCandidate.feasible, true);
  assert.ok(
    typeof topoResp.data.bestCandidate.spiceNetlist === 'string' &&
      topoResp.data.bestCandidate.spiceNetlist.includes('.end'),
  );
});