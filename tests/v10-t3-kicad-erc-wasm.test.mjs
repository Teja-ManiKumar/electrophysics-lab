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
    requestId: `v10-t3-${payload.kind}`,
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

test('v10.0 Track 3 Phase 1: WASM pcbKicadRoundtrip exports & re-imports 4-layer USB-C/QFN24 assembly + schematicErc validates netlists', async (t) => {
  if (!existsSync(wasmPath)) { t.skip('ep_kernel_wasm.wasm not built in this Node-only environment'); return; }
  const preset = createUsbMcu4LayerPreset();

  const exp = await dispatchWasm({
    kind: 'pcbKicadRoundtrip',
    mode: 'export',
    assembly: preset,
  });
  assert.equal(exp.admitted, true, exp.reason ?? 'kicad export failed');
  assert.ok(exp.data.kicadPcb.includes('(kicad_pcb'));
  assert.ok(exp.data.kicadPcb.includes('(footprint '));
  assert.equal(exp.data.footprintCount, preset.footprints.length);

  const imp = await dispatchWasm({
    kind: 'pcbKicadRoundtrip',
    mode: 'import',
    kicadPcb: exp.data.kicadPcb,
    boardName: 'usb_mcu_roundtrip',
  });
  assert.equal(imp.admitted, true, imp.reason ?? 'kicad import failed');
  assert.equal(imp.data.assembly.footprints.length, preset.footprints.length);
  assert.equal(imp.data.assembly.board.segments.length, preset.board.segments.length);
  assert.equal(imp.data.assembly.board.stackup.layer_count, 4);

  const ercOk = await dispatchWasm({
    kind: 'schematicErc',
    supplyV: 5.0,
    components: [
      { id: 'r1', kind: 'resistor', label: 'R1', valueOhm: 1000, netA: 'VDD', netB: 'OUT' },
      { id: 'r2', kind: 'resistor', label: 'R2', valueOhm: 1000, netA: 'OUT', netB: 'GND' },
    ],
  });
  assert.equal(ercOk.admitted, true);
  assert.equal(ercOk.data.erc.clean, true);

  const ercBad = await dispatchWasm({
    kind: 'schematicErc',
    supplyV: 5.0,
    components: [
      { id: 'r1', kind: 'resistor', label: 'R1', valueOhm: 1000, netA: 'VDD', netB: 'nc' },
    ],
  });
  assert.equal(ercBad.admitted, true);
  assert.equal(ercBad.data.erc.clean, false);
  assert.ok(ercBad.data.erc.issues.some((i) => i.code === 'ERC_FLOATING_PIN'));
});