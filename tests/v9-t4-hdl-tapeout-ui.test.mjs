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
    requestId: `v9-t4-ui-${payload.kind}`,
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

test('v9.0 Track 4 Phase 2: all 4 HDL/STA presets & all 4 SKY130A cells execute on WASM + LogicStudio & ChipStudio mount new panels', async (t) => {
  if (!existsSync(wasmPath)) { t.skip('ep_kernel_wasm.wasm not built in this Node-only environment'); return; }
  for (const preset of ['pipeline_sta', 'tff_divider', 'q4_mod4_counter', 'q4_moore_fsm']) {
    const res = await dispatchWasm('logic', {
      kind: 'logicTimingHdl',
      preset,
      clockPeriodPs: 120,
      gateDelayPs: 20,
      tHoldPs: 5,
    });
    assert.equal(res.admitted, true, `${preset}: ${res.reason}`);
    assert.ok(res.data.verilog.includes('module '));
    assert.ok(res.data.vcd.includes('$dumpvars'));
  }

  for (const cellKind of ['sky130_inv1', 'sky130_nand2', 'sky130_nor2', 'sky130_buf2']) {
    const res = await dispatchWasm('soc', {
      kind: 'siliconTapeout',
      cellKind,
    });
    assert.equal(res.admitted, true, `${cellKind}: ${res.reason}`);
    assert.equal(res.data.signoffPass, true, `${cellKind} signoff failed`);
    assert.equal(res.data.drc.clean, true);
    assert.equal(res.data.lvs.clean, true);
  }

  const logicStudio = readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'ui', 'logic', 'LogicStudio.tsx'), 'utf8');
  const chipStudio = readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'ui', 'soc', 'ChipStudio.tsx'), 'utf8');
  assert.ok(logicStudio.includes('<LogicHdlTimingPanel'));
  assert.ok(chipStudio.includes('<SiliconTapeoutPanel'));
});