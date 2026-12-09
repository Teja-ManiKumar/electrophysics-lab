import test from 'node:test';
import assert from 'node:assert/strict';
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
    requestId: `v10-t1-${payload.mode}`,
    workspaceId: 'board',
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

test('v10.0 Track 1 Phase 1: WASM spiceAnalyze executes nonlinear .TRAN rectifier, DC-linearized 2N2222 AC Bode & .SUBCKT OP', async (t) => {
  if (!existsSync(wasmPath)) { t.skip('ep_kernel_wasm.wasm not built in this Node-only environment'); return; }
  const tran = await dispatchWasm({
    kind: 'spiceAnalyze',
    mode: 'tran',
    probeNode: 'out',
    tStopS: 0.003,
    dtS: 0.000015,
    spiceSource: `* Half-Wave Rectifier
V1 in 0 SIN(0 10 1k)
D1 in out 1N4148
R1 out 0 1k
C1 out 0 10u
.end`,
  });
  assert.equal(tran.admitted, true, tran.reason ?? 'TRAN failed');
  assert.ok(tran.data.tran.vMax > 8.5 && tran.data.tran.vMax < 9.6);
  assert.ok(tran.data.tran.points.length >= 50);

  const bjtAc = await dispatchWasm({
    kind: 'spiceAnalyze',
    mode: 'acBode',
    probeNode: 'out',
    fStartHz: 100,
    fStopHz: 100000,
    points: 41,
    spiceSource: `* Biased 2N2222 Common-Emitter Amplifier
VCC vcc 0 DC 12
R1 vcc base 47k
R2 base 0 10k
RC vcc out 2.2k
RE emit 0 470
CE emit 0 100u
VIN in 0 AC 1
CIN in base 10u
Q1 out base emit 2N2222
.end`,
  });
  assert.equal(bjtAc.admitted, true, bjtAc.reason ?? 'BJT AC Bode failed');
  const mid = bjtAc.data.bode.points[20].magDb;
  assert.ok(mid > 20.0, `expected >20 dB BJT AC gain, got ${mid}`);

  const subOp = await dispatchWasm({
    kind: 'spiceAnalyze',
    mode: 'op',
    spiceSource: `.subckt rdiv a b g
R1 a b 1k
R2 b g 1k
.ends
V1 vdd 0 DC 10
X1 vdd mid 0 rdiv
.end`,
  });
  assert.equal(subOp.admitted, true, subOp.reason ?? 'SUBCKT OP failed');
  assert.ok(Math.abs(subOp.data.nodeVoltages.mid - 5.0) < 0.01);
});