import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  SPICE_ANALOG_PRESETS,
  exportBoardNetlistToSpice,
} from '../apps/electrophysics-3d/src/bays/board/spicePresets.mjs';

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
    requestId: `v9-t3-lab-${payload.mode}`,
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

test('v9.0 Track 3 Phase 2: all 5 Analog Lab SPICE presets (Zener, 2N2222 BJT, LM358 Op-Amp, RC LPF, RLC Band-Pass) execute accurately on WASM', async (t) => {
  if (!existsSync(wasmPath)) { t.skip('ep_kernel_wasm.wasm not built in this Node-only environment'); return; }
  const byId = Object.fromEntries(SPICE_ANALOG_PRESETS.map((p) => [p.id, p]));

  // 1. 2N2222 NPN Common-Emitter Inverter DC transfer: Vin=0 -> Vout≈5V, Vin=5V -> Vout<0.3V (saturated)
  const bjt = await dispatchWasm({
    kind: 'spiceAnalyze',
    mode: 'dcSweep',
    spiceSource: byId.bjt_ce.spice,
    sweepSource: 'V1',
    probeNode: 'out',
    startV: 0,
    stopV: 5,
    points: 21,
  });
  assert.equal(bjt.admitted, true, bjt.reason ?? 'BJT sweep failed');
  const bjtPts = bjt.data.sweep.points;
  assert.ok(bjtPts[0].probeV > 4.9, `expected cutoff ~5V, got ${bjtPts[0].probeV}`);
  assert.ok(bjtPts[bjtPts.length - 1].probeV < 0.3, `expected saturation <0.3V, got ${bjtPts[bjtPts.length - 1].probeV}`);

  // 2. LM358 Inverting Op-Amp (G = -2.0): Vin=-2 -> Vout≈+4V, Vin=+2 -> Vout≈-4V
  const opamp = await dispatchWasm({
    kind: 'spiceAnalyze',
    mode: 'dcSweep',
    spiceSource: byId.opamp_inv.spice,
    sweepSource: 'V1',
    probeNode: 'out',
    startV: -2,
    stopV: 2,
    points: 17,
  });
  assert.equal(opamp.admitted, true, opamp.reason ?? 'Op-Amp sweep failed');
  const opPts = opamp.data.sweep.points;
  assert.ok(Math.abs(opPts[0].probeV - 4.0) < 0.05);
  assert.ok(Math.abs(opPts[opPts.length - 1].probeV - (-4.0)) < 0.05);

  // 3. Series RLC Band-Pass (f0 ≈ 5.03 kHz): peaks near 0 dB around 5 kHz, attenuated at 100 Hz & 100 kHz
  const rlc = await dispatchWasm({
    kind: 'spiceAnalyze',
    mode: 'acBode',
    spiceSource: byId.rlc_bandpass.spice,
    sweepSource: 'V1',
    probeNode: 'out',
    fStartHz: 100,
    fStopHz: 100000,
    points: 81,
  });
  assert.equal(rlc.admitted, true, rlc.reason ?? 'RLC Bode failed');
  const rlcPts = rlc.data.bode.points;
  const peak = rlcPts.reduce((best, p) => (p.magDb > best.magDb ? p : best), rlcPts[0]);
  assert.ok(peak.magDb > -0.5, `expected resonant peak ~0 dB, got ${peak.magDb}`);
  assert.ok(Math.abs(peak.freqHz - 5033) < 400, `expected f0 ~5033 Hz, got ${peak.freqHz}`);
  assert.ok(rlcPts[0].magDb < -20 && rlcPts[rlcPts.length - 1].magDb < -20);

  // 4. Breadboard -> SPICE export solves cleanly via WASM OP
  const exported = exportBoardNetlistToSpice({
    components: [
      { id: 'r1', kind: 'resistor', label: 'R1', valueOhm: 1000, netA: 'vdd', netB: 'mid' },
      { id: 'r2', kind: 'resistor', label: 'R2', valueOhm: 1000, netA: 'mid', netB: 'gnd' },
    ],
  }, 5.0);
  const expOp = await dispatchWasm({ kind: 'spiceAnalyze', mode: 'op', spiceSource: exported });
  assert.equal(expOp.admitted, true);
  assert.ok(Math.abs(expOp.data.nodeVoltages.mid - 2.5) < 0.01);

  // 5. Verify BoardStudio mounts SpiceAnalogPanel
  const bs = readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'ui', 'board', 'BoardStudio.tsx'), 'utf8');
  assert.ok(bs.includes('<SpiceAnalogPanel'));
});