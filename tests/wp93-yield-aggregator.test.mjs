// WP-9.3 Hard Acceptance Gate — Multi-domain failure aggregator & Wilson 95% CI
// Exercises the compiled WASM kernel in Node for exact Wilson bounds, ranked
// multi-domain failure attribution, fail-closed UNKNOWN on uncalibrated parts,
// and UNQUALIFIED_NO_GO hardware qualification.
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const WASM_PATH = path.join(ROOT, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');

async function loadWasmDispatcher() {
  if (!fs.existsSync(WASM_PATH)) {
    if (process.env.EP_REQUIRE_WASM === '1') {
      throw new Error(`EP_REQUIRE_WASM=1 set, but compiled WASM is missing at ${WASM_PATH}`);
    }
    return null;
  }
  const bytes = fs.readFileSync(WASM_PATH);
  const mod = await WebAssembly.compile(bytes);
  const imports = {};
  for (const imp of WebAssembly.Module.imports(mod)) {
    imports[imp.module] ??= {};
    if (imp.kind === 'function') imports[imp.module][imp.name] = () => 0;
  }
  const inst = await WebAssembly.instantiate(mod, imports);
  const exp = inst.exports;
  const enc = new TextEncoder();
  const dec = new TextDecoder();

  return (payload, requestId = 'wp93-node-test') => {
    const reqStr = JSON.stringify({
      version: 'ep-kernel/live/1',
      requestId,
      workspaceId: 'silicon',
      payload,
    });
    const reqBytes = enc.encode(reqStr);
    const ptr = exp.ep_wasm_alloc(reqBytes.length);
    new Uint8Array(exp.memory.buffer, ptr, reqBytes.length).set(reqBytes);
    const outLen = exp.ep_wasm_dispatch(ptr, reqBytes.length);
    exp.ep_wasm_free(ptr, reqBytes.length);
    const outPtr = exp.ep_wasm_out_ptr();
    return JSON.parse(dec.decode(new Uint8Array(exp.memory.buffer, outPtr, outLen)));
  };
}

test('WP-9.3: WASM yieldReport computes exact Wilson 95% CI and ranks multi-domain failures', async (t) => {
  const dispatch = await loadWasmDispatcher();
  if (!dispatch) {
    t.skip('ep_kernel_wasm.wasm not built in this Node-only environment');
    return;
  }
  const res = dispatch({
    kind: 'yieldReport',
    deviceFamily: 'sky130a',
    trials: 300,
    seed: 2026,
    cornerMode: 'ALL',
    nominalTempC: 30,
    tempSigmaC: 15,
    nominalVddV: 1.85,
    supplyRipple: 'pct_10',
    radix: 4,
    minNoiseMarginV: 0.28,
    maxDelayPs: 80,
    traceTempC: 1100,
    pcbTempC: 270,
    junctionTempC: 210,
    cryoLoadW: 0.015,
  });

  assert.equal(res.admitted, true);
  assert.equal(res.data.format, 'invention-lab/yield-report/1');
  const sim = res.data.conditionalSimulatedYield;
  assert.equal(sim.status, 'CALIBRATED');
  assert.equal(sim.passedTrials + sim.failedTrials, 300);
  assert.ok(sim.wilson95LowerPct >= 0 && sim.wilson95LowerPct <= sim.buildSuccessPct);
  assert.ok(sim.wilson95UpperPct >= sim.buildSuccessPct && sim.wilson95UpperPct <= 100);
  assert.equal(res.data.physicalHardwareQualification.status, 'UNQUALIFIED_NO_GO');

  const domains = new Set(res.data.rankedFailures.map((f) => f.domain));
  for (const expected of [
    'sky130_soa_overstress',
    'multi_radix_noise_margin_collapse',
    'copper_fusing',
    'fr4_delamination',
    'silicon_thermal_runaway',
    'cryo_quench',
  ]) {
    assert.ok(domains.has(expected), `expected domain ${expected} in rankedFailures`);
  }
});

test('WP-9.3: WASM yieldReport returns UNKNOWN fail-closed when any component is uncalibrated', async (t) => {
  const dispatch = await loadWasmDispatcher();
  if (!dispatch) {
    t.skip('ep_kernel_wasm.wasm not built in this Node-only environment');
    return;
  }
  const res = dispatch({
    kind: 'yieldReport',
    deviceFamily: 'sky130a',
    trials: 100,
    seed: 2026,
    uncalibratedComponents: ['CUSTOM_UNSEALED_FET_1'],
  });
  assert.equal(res.admitted, true);
  const sim = res.data.conditionalSimulatedYield;
  assert.equal(sim.status, 'UNKNOWN');
  assert.equal(sim.buildSuccessPct, null);
  assert.equal(sim.wilson95LowerPct, null);
  assert.match(sim.unknownReason, /INSUFFICIENT_MODEL_DATA/);
  assert.equal(res.data.physicalHardwareQualification.status, 'UNQUALIFIED_NO_GO');
});
