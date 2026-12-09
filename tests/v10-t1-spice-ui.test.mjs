import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { SPICE_ANALOG_PRESETS } from '../apps/electrophysics-3d/src/bays/board/spicePresets.mjs';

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
    requestId: `v10-t1-ui-${payload.mode}`,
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

test('v10.0 Track 1 Phase 2: new .TRAN rectifier, linearized 2N2222 AC & .SUBCKT presets pass on WASM + UI exposes TRAN plotter', async (t) => {
  if (!existsSync(wasmPath)) { t.skip('ep_kernel_wasm.wasm not built in this Node-only environment'); return; }
  const byId = Object.fromEntries(SPICE_ANALOG_PRESETS.map((p) => [p.id, p]));
  assert.ok(byId.half_wave_rect && byId.bjt_ce_ac && byId.subckt_rdiv, 'missing v10 SPICE presets');

  const rect = await dispatchWasm({
    kind: 'spiceAnalyze',
    mode: 'tran',
    spiceSource: byId.half_wave_rect.spice,
    probeNode: byId.half_wave_rect.probeNode,
    tStopS: byId.half_wave_rect.tStopS,
    dtS: byId.half_wave_rect.dtS,
  });
  assert.equal(rect.admitted, true, rect.reason ?? 'half_wave_rect failed');
  assert.ok(rect.data.tran.vMax > 8.5 && rect.data.tran.vMax < 9.6);
  assert.ok(rect.data.tran.vMin >= -0.05);

  const bjtAc = await dispatchWasm({
    kind: 'spiceAnalyze',
    mode: 'acBode',
    spiceSource: byId.bjt_ce_ac.spice,
    sweepSource: byId.bjt_ce_ac.sweepSource,
    probeNode: byId.bjt_ce_ac.probeNode,
    fStartHz: byId.bjt_ce_ac.fStartHz,
    fStopHz: byId.bjt_ce_ac.fStopHz,
    points: 41,
  });
  assert.equal(bjtAc.admitted, true, bjtAc.reason ?? 'bjt_ce_ac failed');
  assert.ok(bjtAc.data.bode.points[20].magDb > 20.0);

  const subOp = await dispatchWasm({
    kind: 'spiceAnalyze',
    mode: 'op',
    spiceSource: byId.subckt_rdiv.spice,
  });
  assert.equal(subOp.admitted, true, subOp.reason ?? 'subckt_rdiv failed');
  assert.ok(Math.abs(subOp.data.nodeVoltages.mid - 5.0) < 0.01);

  const panel = readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'ui', 'board', 'SpiceAnalogPanel.tsx'), 'utf8');
  const contracts = readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'desktop', 'contracts.ts'), 'utf8');
  assert.ok(panel.includes('spice-tran-svg') && panel.includes("['op', 'dcSweep', 'acBode', 'tran']"));
  assert.ok(contracts.includes('tStopS?: number;') && contracts.includes('dtS?: number;'));
});