import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { VERILOG_RTL_PRESETS } from '../apps/electrophysics-3d/src/bays/logic/verilogPresets.mjs';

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
    requestId: 'v10-t2-ui',
    workspaceId: 'logic',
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

test('v10.0 Track 2 Phase 2: all 4 Verilog-2005 RTL presets synthesize cleanly on WASM + LogicHdlTimingPanel exposes RTL editor', async (t) => {
  if (!existsSync(wasmPath)) { t.skip('ep_kernel_wasm.wasm not built in this Node-only environment'); return; }
  assert.equal(VERILOG_RTL_PRESETS.length, 4);

  for (const preset of VERILOG_RTL_PRESETS) {
    const res = await dispatchWasm({
      kind: 'logicTimingHdl',
      preset: 'custom_verilog',
      verilogSource: preset.source,
      clockPeriodPs: preset.clockPeriodPs,
      gateDelayPs: preset.gateDelayPs,
      tHoldPs: preset.tHoldPs,
      maxTicks: preset.clockPeriodPs * 5,
    });
    assert.equal(res.admitted, true, `${preset.id}: ${res.reason}`);
    assert.ok(res.data.synthSummary, `${preset.id} missing synthSummary`);
    assert.equal(res.data.sta.timingMet, true, `${preset.id} failed STA`);
    assert.ok(res.data.probes.length >= 3, `${preset.id} missing waveform probes`);
    assert.ok(res.data.verilog.includes(`module ${res.data.moduleName}`));
    assert.ok(res.data.vcd.includes('$dumpvars'));
  }

  const panel = readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'ui', 'logic', 'LogicHdlTimingPanel.tsx'), 'utf8');
  const contracts = readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'desktop', 'contracts.ts'), 'utf8');
  assert.ok(panel.includes('logic-rtl-editor') && panel.includes('logic-rtl-template-select') && panel.includes('logic-synth-summary'));
  assert.ok(contracts.includes('verilogSource?: string;'));
});