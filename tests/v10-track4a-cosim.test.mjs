import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { COSIM_PRESETS, formatCosimTime } from '../apps/electrophysics-3d/src/bays/board/cosimPresets.mjs';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const WASM_PATH = path.join(ROOT, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');
const encoder = new TextEncoder();
const decoder = new TextDecoder();

let cachedExp = null;
async function dispatchWasm(payload) {
  if (!cachedExp) {
    const mod = await WebAssembly.compile(readFileSync(WASM_PATH));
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
    requestId: 'v10-track4a-wasm',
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

test('Track 4A presets and time formatter are well-formed', () => {
  assert.ok(COSIM_PRESETS.length >= 4);
  assert.equal(formatCosimTime(240_000_000), '240.0 us');
  assert.equal(formatCosimTime(20_000), '20.0 ns');
  assert.equal(formatCosimTime(500), '500 ps');
});

test('Track 4A WASM: ATmega328P PWM drives RC low-pass filter to ~2.5 V with thermal rise', async (t) => {
  if (!existsSync(WASM_PATH)) {
    t.skip('ep_kernel_wasm.wasm not built in this Node-only environment');
    return;
  }
  const res = await dispatchWasm({
    kind: 'mixedSignalCosim',
    driverKind: 'avr_pwm',
    pwmDuty: 127,
    avrCycles: 3840,
    vddV: 5.0,
    loadTopology: 'rc_lowpass',
    rOhm: 1000,
    cF: 47e-9,
    rThetaCW: 65,
  });
  assert.equal(res.admitted, true, JSON.stringify(res));
  assert.equal(res.data.pinName, 'PD6');
  assert.ok(Math.abs(res.data.metrics.steadyWindowMeanV - 2.5) < 0.25);
  assert.ok(res.data.metrics.steadyStateTempC > 25.0);
  assert.ok(res.data.samples.length >= 20);
});

test('Track 4A WASM: Verilog-2005 RTL output drives analog RC load & refuses bad RTL fail-closed', async (t) => {
  if (!existsSync(WASM_PATH)) {
    t.skip('ep_kernel_wasm.wasm not built in this Node-only environment');
    return;
  }
  const rtlPreset = COSIM_PRESETS.find((p) => p.id === 'rtl_div2_rc');
  const res = await dispatchWasm({
    kind: 'mixedSignalCosim',
    driverKind: 'verilog_rtl',
    verilogSource: rtlPreset.verilogSource,
    rtlOutputPin: rtlPreset.rtlOutputPin,
    clockPeriodPs: rtlPreset.clockPeriodPs,
    vddV: rtlPreset.vddV,
    loadTopology: rtlPreset.loadTopology,
    rOhm: rtlPreset.rOhm,
    cF: rtlPreset.cF,
  });
  assert.equal(res.admitted, true, JSON.stringify(res));
  assert.equal(res.data.moduleName, 'clk_div2');
  assert.equal(res.data.pinName, 'q');
  assert.ok(res.data.digitalEdges >= 4);
  assert.ok(res.data.metrics.vOutMaxV > 2.0);

  const bad = await dispatchWasm({
    kind: 'mixedSignalCosim',
    driverKind: 'verilog_rtl',
    verilogSource: 'module broken(input clk; endmodule',
  });
  assert.equal(bad.admitted, false);
});