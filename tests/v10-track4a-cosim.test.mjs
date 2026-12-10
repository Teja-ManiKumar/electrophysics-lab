import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { COSIM_PRESETS, formatCosimTime } from '../apps/electrophysics-3d/src/bays/board/cosimPresets.mjs';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const WASM_PATH = path.join(ROOT, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');
const JS_BINDING = path.join(ROOT, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.js');

async function loadKernel() {
  assert.ok(existsSync(WASM_PATH), `Missing WASM binary: ${WASM_PATH}`);
  const mod = await import(new URL('../apps/electrophysics-3d/public/wasm/ep_kernel_wasm.js', import.meta.url));
  const bytes = readFileSync(WASM_PATH);
  await mod.default(bytes);
  return (payload) => JSON.parse(mod.dispatch_live_json(JSON.stringify({
    version: 'ep-kernel/live/1',
    requestId: 'v10-track4a-wasm',
    workspaceId: 'board',
    payload,
  })));
}

test('Track 4A presets and time formatter are well-formed', () => {
  assert.ok(COSIM_PRESETS.length >= 4);
  assert.equal(formatCosimTime(240_000_000), '240.0 us');
  assert.equal(formatCosimTime(20_000), '20.0 ns');
  assert.equal(formatCosimTime(500), '500 ps');
});

test('Track 4A WASM: ATmega328P PWM drives RC low-pass filter to ~2.5 V with thermal rise', async (t) => {
  if (!existsSync(WASM_PATH) || !existsSync(JS_BINDING)) {
    t.skip('WASM build not present');
    return;
  }
  const dispatch = await loadKernel();
  const res = dispatch({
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
  if (!existsSync(WASM_PATH) || !existsSync(JS_BINDING)) {
    t.skip('WASM build not present');
    return;
  }
  const dispatch = await loadKernel();
  const rtlPreset = COSIM_PRESETS.find((p) => p.id === 'rtl_div2_rc');
  const res = dispatch({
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

  const bad = dispatch({
    kind: 'mixedSignalCosim',
    driverKind: 'verilog_rtl',
    verilogSource: 'module broken(input clk; endmodule',
  });
  assert.equal(bad.admitted, false);
});