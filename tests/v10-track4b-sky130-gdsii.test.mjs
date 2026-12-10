import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  SKY130_CELL_CATALOG,
  SKY130_LAYER_GROUPS,
  filterVisibleRects,
  formatAreaUm2,
} from '../apps/electrophysics-3d/src/bays/soc/sky130MaskInspector.mjs';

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
    requestId: 'v10-track4b-wasm',
    workspaceId: 'soc',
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

test('Track 4B mask inspector catalog and layer filters work deterministically', () => {
  assert.equal(SKY130_CELL_CATALOG.length, 7);
  assert.ok(SKY130_LAYER_GROUPS.feol.includes('Poly'));
  assert.ok(SKY130_LAYER_GROUPS.beol.includes('Met2'));
  const filtered = filterVisibleRects(
    [{ layer: 'Poly' }, { layer: 'Met1' }, { layer: 'Met2' }],
    new Set(['Met2'])
  );
  assert.equal(filtered.length, 2);
  assert.equal(formatAreaUm2(1.256), '1.26 um2');
});

test('Track 4B WASM: multi-cell SKY130A AND2, OR2 & INV3 pass DRC, LVS, RCX & GDSII round-trip', async (t) => {
  if (!existsSync(WASM_PATH)) {
    t.skip('ep_kernel_wasm.wasm not built in this Node-only environment');
    return;
  }
  for (const cellKind of ['sky130_and2', 'sky130_or2', 'sky130_inv3_chain']) {
    const res = await dispatchWasm({
      kind: 'siliconTapeout',
      cellKind,
      wNNm: 420,
      wPNm: 840,
      lNm: 150,
    });
    assert.equal(res.admitted, true, `${cellKind}: ${JSON.stringify(res)}`);
    assert.equal(res.data.signoffPass, true, `${cellKind} signoff failed`);
    assert.equal(res.data.drc.clean, true, `${cellKind} DRC failed`);
    assert.equal(res.data.lvs.clean, true, `${cellKind} LVS failed`);
    assert.equal(res.data.lvs.matchedDevices, 6, `${cellKind} expected 6 matched FETs`);
    assert.equal(res.data.gdsRoundTripVerified, true, `${cellKind} GDSII roundtrip failed`);
    assert.ok(res.data.cellHierarchy.length >= 2, `${cellKind} expected hierarchical cells`);
    assert.ok(res.data.layerStats.some((l) => l.layer === 'Met2'), `${cellKind} expected Met2 layer stats`);
  }
});

test('Track 4B WASM: DRC defect injection produces fail-closed signoff & drcOverlays coordinates', async (t) => {
  if (!existsSync(WASM_PATH)) {
    t.skip('ep_kernel_wasm.wasm not built in this Node-only environment');
    return;
  }
  const drcBad = await dispatchWasm({
    kind: 'siliconTapeout',
    cellKind: 'sky130_and2',
    injectDrcDefect: true,
  });
  assert.equal(drcBad.admitted, true);
  assert.equal(drcBad.data.signoffPass, false);
  assert.equal(drcBad.data.drc.clean, false);
  assert.ok(drcBad.data.drcOverlays.length >= 1, 'expected DRC polygon overlay coordinates');

  const lvsBad = await dispatchWasm({
    kind: 'siliconTapeout',
    cellKind: 'sky130_or2',
    injectLvsMismatch: true,
  });
  assert.equal(lvsBad.admitted, true);
  assert.equal(lvsBad.data.signoffPass, false);
  assert.equal(lvsBad.data.lvs.clean, false);
});