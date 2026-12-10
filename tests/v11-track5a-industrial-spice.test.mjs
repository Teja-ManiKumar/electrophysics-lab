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
    requestId: `v11-t5a-${payload.mode}`,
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

test('Track 5A: Industrial SPICE presets & UI hooks (.NOISE, .FOUR/FFT, .STEP PARAM) are registered', () => {
  const byId = Object.fromEntries(SPICE_ANALOG_PRESETS.map((p) => [p.id, p]));
  assert.ok(byId.rc_kbtc_noise && byId.rectifier_thd_fft && byId.step_rc_corner);
  const panel = readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'ui', 'board', 'SpiceAnalogPanel.tsx'), 'utf8');
  assert.ok(panel.includes('spice-noise-svg'));
  assert.ok(panel.includes('spice-fft-svg'));
  assert.ok(panel.includes('spice-step-svg'));
});

test('Track 5A WASM: .NOISE adjoint solver matches kT/C equipartition theorem within 2%', async (t) => {
  if (!existsSync(wasmPath)) { t.skip('ep_kernel_wasm.wasm not built in this Node-only environment'); return; }
  const byId = Object.fromEntries(SPICE_ANALOG_PRESETS.map((p) => [p.id, p]));
  const p = byId.rc_kbtc_noise;
  const resp = await dispatchWasm({
    kind: 'spiceAnalyze',
    mode: 'noise',
    spiceSource: p.spice,
    sweepSource: p.sweepSource,
    probeNode: p.probeNode,
    fStartHz: p.fStartHz,
    fStopHz: p.fStopHz,
    points: 161,
    tempC: p.tempC,
  });
  assert.equal(resp.admitted, true, resp.reason ?? 'noise failed');
  const expectedRms = Math.sqrt((1.380649e-23 * 300.0) / 100e-12);
  const relErr = Math.abs(resp.data.noise.integratedRmsV - expectedRms) / expectedRms;
  assert.ok(relErr < 0.02, `kT/C RMS error ${(relErr * 100).toFixed(2)}% exceeds 2%`);
  assert.equal(resp.data.noise.contributors[0].label, 'R1');
});

test('Track 5A WASM: .FOUR / FFT extracts rectifier THD & .STEP PARAM sweeps RC f(-3dB) corners', async (t) => {
  if (!existsSync(wasmPath)) { t.skip('ep_kernel_wasm.wasm not built in this Node-only environment'); return; }
  const byId = Object.fromEntries(SPICE_ANALOG_PRESETS.map((p) => [p.id, p]));

  const fftResp = await dispatchWasm({
    kind: 'spiceAnalyze',
    mode: 'fft',
    spiceSource: byId.rectifier_thd_fft.spice,
    probeNode: byId.rectifier_thd_fft.probeNode,
    tStopS: byId.rectifier_thd_fft.tStopS,
    dtS: byId.rectifier_thd_fft.dtS,
    fundamentalHz: byId.rectifier_thd_fft.fundamentalHz,
  });
  assert.equal(fftResp.admitted, true, fftResp.reason ?? 'fft failed');
  assert.ok(fftResp.data.fourier.thdPct > 25.0, `expected high THD, got ${fftResp.data.fourier.thdPct}`);
  assert.equal(fftResp.data.fourier.harmonics.length, 9);

  const stepResp = await dispatchWasm({
    kind: 'spiceAnalyze',
    mode: 'step',
    spiceSource: byId.step_rc_corner.spice,
    sweepSource: byId.step_rc_corner.sweepSource,
    probeNode: byId.step_rc_corner.probeNode,
    fStartHz: byId.step_rc_corner.fStartHz,
    fStopHz: byId.step_rc_corner.fStopHz,
    points: 61,
    stepAnalysis: 'acBode',
  });
  assert.equal(stepResp.admitted, true, stepResp.reason ?? 'step failed');
  assert.equal(stepResp.data.step.runs.length, 4);
  const fcs = stepResp.data.step.runs.map((r) => r.meas.f3dbHz);
  assert.ok(fcs[0] > fcs[1] && fcs[1] > fcs[2] && fcs[2] > fcs[3], `expected monotone f(-3dB), got ${fcs}`);

  const badNoise = await dispatchWasm({
    kind: 'spiceAnalyze',
    mode: 'noise',
    spiceSource: byId.rc_kbtc_noise.spice,
    tempC: -300,
  });
  assert.equal(badNoise.admitted, false);
});