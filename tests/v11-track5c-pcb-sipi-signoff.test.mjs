import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { createUsbMcu4LayerPreset } from '../apps/electrophysics-3d/src/bays/board/pcbLayoutModel.mjs';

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
    requestId: `v11-t5c-${payload.kind}`,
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

test('Track 5C: PcbEditorPanel exposes SI/PI + Fab Signoff button and charts panel', () => {
  const panel = readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'ui', 'board', 'PcbEditorPanel.tsx'), 'utf8');
  assert.ok(panel.includes('pcb-sipi-signoff-btn'));
  assert.ok(panel.includes('track5c-sipi-charts'));
  assert.ok(panel.includes("kind: 'pcbSipiSignoff'"));
});

test('Track 5C WASM: pcbSipiSignoff verifies S-parameter passivity, diff-pair Z_diff, PDN Z(f), and fail-closed gating', async (t) => {
  if (!existsSync(wasmPath)) { t.skip('ep_kernel_wasm.wasm not built in this Node-only environment'); return; }

  const preset = createUsbMcu4LayerPreset();
  const asm = {
    ...preset,
    board: {
      ...preset.board,
      segments: [
        {
          id: 'T_USB_DP',
          net: 'USB_DP',
          layer: 'FCu',
          x1_mm: 18.0,
          y1_mm: 32.0,
          x2_mm: 48.0,
          y2_mm: 32.0,
          width_mm: 0.28,
          is_power_net: false,
          max_voltage_v: 3.3,
        },
        {
          id: 'T_USB_DN',
          net: 'USB_DN',
          layer: 'FCu',
          x1_mm: 18.0,
          y1_mm: 32.48,
          x2_mm: 48.0,
          y2_mm: 32.48,
          width_mm: 0.28,
          is_power_net: false,
          max_voltage_v: 3.3,
        },
        {
          id: 'T_3V3_BUS',
          net: '3V3',
          layer: 'FCu',
          x1_mm: 18.0,
          y1_mm: 36.0,
          x2_mm: 48.0,
          y2_mm: 36.0,
          width_mm: 0.80,
          is_power_net: true,
          max_voltage_v: 3.3,
        },
      ],
    },
  };

  const passResp = await dispatchWasm({
    kind: 'pcbSipiSignoff',
    assembly: asm,
    config: {
      railNet: '3V3',
      railVoltageV: 3.3,
      maxRipplePct: 5.0,
      transientCurrentA: 0.5,
      decaps: [
        { refdes: 'C1', capacitanceF: 10e-6, esrOhm: 0.012, eslH: 0.95e-9 },
        { refdes: 'C2', capacitanceF: 100e-9, esrOhm: 0.025, eslH: 0.65e-9 },
        { refdes: 'C3', capacitanceF: 10e-9, esrOhm: 0.045, eslH: 0.45e-9 },
      ],
    },
  });

  assert.equal(passResp.admitted, true, `pcbSipiSignoff refused: ${passResp.reason}`);
  const d = passResp.data;
  assert.equal(d.overallSignoffPass, true, `unexpected signoff block: ${JSON.stringify(d.blockingReasons)}`);
  assert.equal(d.drcClean, true);
  assert.equal(d.gerberValid, true);
  assert.equal(d.excellonValid, true);
  assert.equal(d.siPass, true);
  assert.equal(d.piPass, true);
  assert.equal(d.thermalPass, true);
  assert.equal(d.channel.passiveVerified, true);
  assert.ok(d.channel.sParams.length >= 20);
  assert.ok(d.channel.tdr.length >= 20);
  assert.equal(d.diffPairs.length, 1);
  assert.equal(d.diffPairs[0].pass, true);
  assert.ok(d.diffPairs[0].zDiffOhm > 81 && d.diffPairs[0].zDiffOhm < 99);
  assert.ok(d.pdn.zPeakOhm <= d.pdn.zTargetOhm);

  const failResp = await dispatchWasm({
    kind: 'pcbSipiSignoff',
    assembly: asm,
    config: {
      railNet: '3V3',
      railVoltageV: 3.3,
      maxRipplePct: 2.0,
      transientCurrentA: 10.0,
    },
  });
  assert.equal(failResp.admitted, true);
  assert.equal(failResp.data.piPass, false);
  assert.equal(failResp.data.overallSignoffPass, false);
  assert.ok(failResp.data.blockingReasons.length >= 1);
});