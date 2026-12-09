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
    requestId: `v9-t4-${payload.kind}`,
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

test('v9.0 Track 4 Phase 1: WASM logicTimingHdl verifies STA, setup/hold failures, Q4 counters, Verilog-2005 & VCD + siliconTapeout verifies SKY130A GDSII/DRC/LVS/RCX', async (t) => {
  if (!existsSync(wasmPath)) { t.skip('ep_kernel_wasm.wasm not built in this Node-only environment'); return; }
  // 1. Clean 120 ps pipeline -> timingMet=true, criticalPath=75 ps, valid Verilog & VCD
  const cleanPipe = await dispatchWasm('logic', {
    kind: 'logicTimingHdl',
    preset: 'pipeline_sta',
    clockPeriodPs: 120,
    gateDelayPs: 25,
    tHoldPs: 5,
  });
  assert.equal(cleanPipe.admitted, true, cleanPipe.reason ?? 'pipeline_sta failed');
  assert.equal(cleanPipe.data.sta.timingMet, true);
  assert.equal(cleanPipe.data.sta.criticalPathPs, 75);
  assert.equal(cleanPipe.data.dynamicTiming.clean, true);
  assert.ok(cleanPipe.data.verilog.includes('module ep_sync_pipeline'));
  assert.ok(cleanPipe.data.vcd.includes('$timescale 1ps $end'));
  assert.equal(cleanPipe.data.probes.length, 4);

  // 2. Fast 70 ps clock -> negative setup slack (-5 ps) & dynamic Setup violation caught
  const fastPipe = await dispatchWasm('logic', {
    kind: 'logicTimingHdl',
    preset: 'pipeline_sta',
    clockPeriodPs: 70,
    gateDelayPs: 25,
    tHoldPs: 5,
  });
  assert.equal(fastPipe.admitted, true);
  assert.equal(fastPipe.data.sta.timingMet, false);
  assert.equal(fastPipe.data.sta.setupSlackPs, -5);
  assert.equal(fastPipe.data.dynamicTiming.clean, false);

  // 3. Q4 Mod-4 Counter executes with radix=4
  const q4Cnt = await dispatchWasm('logic', {
    kind: 'logicTimingHdl',
    preset: 'q4_mod4_counter',
    clockPeriodPs: 100,
  });
  assert.equal(q4Cnt.admitted, true);
  assert.equal(q4Cnt.data.radix, 4);
  assert.ok(q4Cnt.data.verilog.includes('module ep_q4_mod4_counter'));

  // 4. SKY130A clean tape-out for sky130_inv1 and hierarchical sky130_buf2
  const invTape = await dispatchWasm('soc', {
    kind: 'siliconTapeout',
    cellKind: 'sky130_inv1',
    wNNm: 420,
    wPNm: 840,
    lNm: 150,
  });
  assert.equal(invTape.admitted, true, invTape.reason ?? 'sky130_inv1 tapeout failed');
  assert.equal(invTape.data.signoffPass, true);
  assert.equal(invTape.data.drc.clean, true);
  assert.equal(invTape.data.lvs.clean, true);
  assert.ok(invTape.data.rcx.totalCapacitanceFf > 1.0);
  assert.ok(invTape.data.spiceNetlist.includes('.subckt'));
  assert.equal(invTape.data.gdsiiSha256.length, 64);
  const gdsBuf = Buffer.from(invTape.data.gdsiiBase64, 'base64');
  assert.equal(gdsBuf.length, invTape.data.gdsiiByteLen);
  // GDSII v6.0 HEADER record: 0x0006 0x0002 0x0258 (600)
  assert.equal(gdsBuf[0], 0x00);
  assert.equal(gdsBuf[1], 0x06);
  assert.equal(gdsBuf[4], 0x02);
  assert.equal(gdsBuf[5], 0x58);
  assert.ok(invTape.data.rects.length > 10);

  const bufTape = await dispatchWasm('soc', {
    kind: 'siliconTapeout',
    cellKind: 'sky130_buf2',
  });
  assert.equal(bufTape.admitted, true);
  assert.equal(bufTape.data.signoffPass, true);

  // 5. Fail-closed SKY130A DRC & LVS checks
  const badDrc = await dispatchWasm('soc', {
    kind: 'siliconTapeout',
    cellKind: 'sky130_inv1',
    injectDrcDefect: true,
  });
  assert.equal(badDrc.admitted, true);
  assert.equal(badDrc.data.signoffPass, false);
  assert.equal(badDrc.data.drc.clean, false);

  const badLvs = await dispatchWasm('soc', {
    kind: 'siliconTapeout',
    cellKind: 'sky130_nand2',
    injectLvsMismatch: true,
  });
  assert.equal(badLvs.admitted, true);
  assert.equal(badLvs.data.signoffPass, false);
  assert.equal(badLvs.data.lvs.clean, false);
});