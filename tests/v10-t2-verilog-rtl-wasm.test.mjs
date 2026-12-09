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
    requestId: 'v10-t2-rtl',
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

test('v10.0 Track 2 Phase 1: WASM logicTimingHdl synthesizes user Verilog-2005 RTL (3-bit counter) with STA, VCD & fail-closed syntax checks', async (t) => {
  if (!existsSync(wasmPath)) { t.skip('ep_kernel_wasm.wasm not built in this Node-only environment'); return; }
  const ok = await dispatchWasm({
    kind: 'logicTimingHdl',
    preset: 'custom_verilog',
    clockPeriodPs: 150,
    gateDelayPs: 15,
    tHoldPs: 5,
    maxTicks: 700,
    verilogSource: `module counter3(input clk, input rst, input en, output reg [2:0] count);
  always @(posedge clk) begin
    if (rst) count <= 3'd0;
    else if (en) count <= count + 3'd1;
  end
endmodule`,
  });
  assert.equal(ok.admitted, true, ok.reason ?? 'Verilog synthesis refused');
  assert.equal(ok.data.moduleName, 'counter3');
  assert.equal(ok.data.synthSummary.dffCount, 3);
  assert.ok(ok.data.synthSummary.gateCount > 0);
  assert.equal(ok.data.sta.timingMet, true);
  assert.equal(ok.data.dynamicTiming.clean, true);
  assert.ok(ok.data.probes.some((p) => p.label === 'count_0'));
  assert.ok(ok.data.vcd.includes('$var wire 1'));

  const bad = await dispatchWasm({
    kind: 'logicTimingHdl',
    preset: 'custom_verilog',
    verilogSource: 'module bad(input a, output y); assign y = unknown_sig; endmodule',
  });
  assert.equal(bad.admitted, false);
  assert.ok(bad.reason.includes('unknown_sig'));
});