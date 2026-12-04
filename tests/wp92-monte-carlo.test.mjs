// WP-9.2 Hard Acceptance Gate — Standalone Monte Carlo yield engine
// Executes the real compiled `ep_kernel_wasm.wasm` in Node to verify
// deterministic 1,000-trial repeatability, nonzero spread, chunked parity,
// and fail-closed admission refusals with zero external simulators.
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
    if (imp.kind === 'function') {
      imports[imp.module][imp.name] = () => 0;
    }
  }
  const inst = await WebAssembly.instantiate(mod, imports);
  const exp = inst.exports;
  const enc = new TextEncoder();
  const dec = new TextDecoder();

  return (payload, requestId = 'wp92-node-test') => {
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
    const outBytes = new Uint8Array(exp.memory.buffer, outPtr, outLen);
    return JSON.parse(dec.decode(outBytes));
  };
}

test('WP-9.2: WASM kernel runs 1,000-trial Latin-Hypercube Monte Carlo sweep with bit-identical replay and nonzero spread', async (t) => {
  const dispatch = await loadWasmDispatcher();
  if (!dispatch) {
    t.skip('ep_kernel_wasm.wasm not built in this Node-only environment');
    return;
  }

  const payload = {
    kind: 'monteCarloSweep',
    deviceFamily: 'sky130a',
    trials: 1000,
    seed: 2026,
    cornerMode: 'ALL',
    nominalTempC: 30,
    tempSigmaC: 15,
    nominalVddV: 1.8,
    supplyRipple: 'pct_10',
    resistorTol: 'pct_5',
    capacitorTol: 'pct_5',
    includeMismatch: true,
  };

  const r1 = dispatch(payload, 'wp92-run-1');
  const r2 = dispatch(payload, 'wp92-run-2');

  assert.equal(r1.admitted, true);
  assert.equal(r1.backend, 'wasm');
  assert.equal(r1.data.completedTrials, 1000);
  assert.equal(r1.data.passed + r1.data.failed, 1000);
  assert.equal(r1.data.passed, r2.data.passed, 'identical seed survival count');
  assert.equal(r1.data.failed, r2.data.failed, 'identical seed failure count');
  assert.deepEqual(r1.data.delayPs, r2.data.delayPs, 'bit-identical delay quantiles');
  assert.deepEqual(r1.data.powerUw, r2.data.powerUw, 'bit-identical power quantiles');
  assert.equal(r1.data.digestSha256, r2.data.digestSha256, 'identical SHA-256 digest');

  // Nonzero spread under tolerance sweep
  assert.ok(r1.data.delayPs.p95 > r1.data.delayPs.p50 && r1.data.delayPs.p50 > r1.data.delayPs.p05);
  assert.ok(r1.data.powerUw.p95 > r1.data.powerUw.p50 && r1.data.powerUw.p50 > r1.data.powerUw.p05);
  assert.ok(r1.data.failures.soaOverstress > 0, '±10% ripple on 1.8 V triggers SKY130 1.95 V SOA failures');

  // Chunked streaming (5 x 200) sums to exact full survival counts
  let chunkPass = 0;
  let chunkFail = 0;
  for (let start = 0; start < 1000; start += 200) {
    const ch = dispatch({ ...payload, startTrial: start, chunkSize: 200 }, `wp92-chunk-${start}`);
    assert.equal(ch.admitted, true);
    assert.equal(ch.data.completedTrials, 200);
    chunkPass += ch.data.passed;
    chunkFail += ch.data.failed;
  }
  assert.equal(chunkPass, r1.data.passed);
  assert.equal(chunkFail, r1.data.failed);
});

test('WP-9.2: WASM Monte Carlo refuses over-budget trials, degenerate seed 0, and ASAP7 fail-closed', async (t) => {
  const dispatch = await loadWasmDispatcher();
  if (!dispatch) {
    t.skip('ep_kernel_wasm.wasm not built in this Node-only environment');
    return;
  }

  const over = dispatch({ kind: 'monteCarloSweep', trials: 100000, seed: 2026 });
  assert.equal(over.admitted, false);
  assert.match(over.reason, /trial cap/i);

  const zeroSeed = dispatch({ kind: 'monteCarloSweep', trials: 1000, seed: 0 });
  assert.equal(zeroSeed.admitted, false);
  assert.match(zeroSeed.reason, /degenerate seed/i);

  const asap = dispatch({ kind: 'monteCarloSweep', deviceFamily: 'asap7', trials: 1000, seed: 2026, nominalVddV: 0.7 });
  assert.equal(asap.admitted, false);
  assert.match(asap.reason, /INSUFFICIENT_MODEL_DATA/);
});
