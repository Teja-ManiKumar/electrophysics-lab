import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  buildPcbFromSchematicNetlist,
  createUsbMcu4LayerPreset,
  getAbsolutePads,
} from '../apps/electrophysics-3d/src/bays/board/pcbLayoutModel.mjs';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const wasmPath = path.join(repoRoot, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');
const encoder = new TextEncoder();
const decoder = new TextDecoder();

async function dispatchWasm(payload) {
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
  const reqBytes = encoder.encode(JSON.stringify({
    version: 'ep-kernel/live/1',
    requestId: 'v9-t1-studio',
    workspaceId: 'board',
    payload,
  }));
  const ptr = inst.exports.ep_wasm_alloc(reqBytes.length);
  try {
    new Uint8Array(mem.buffer, ptr, reqBytes.length).set(reqBytes);
    const outLen = inst.exports.ep_wasm_dispatch(ptr, reqBytes.length);
    const outPtr = inst.exports.ep_wasm_out_ptr();
    const len = Math.min(outLen, inst.exports.ep_wasm_out_len());
    return JSON.parse(decoder.decode(new Uint8Array(mem.buffer, outPtr, len)));
  } finally {
    inst.exports.ep_wasm_free(ptr, reqBytes.length);
  }
}

test('v9.0 Track 1 Phase 2: 4-Layer USB-C/QFN24 preset & Schematic->PCB sync pass live WASM DRC + JLCPCB .zip export', async (t) => {
  if (!existsSync(wasmPath)) { t.skip('ep_kernel_wasm.wasm not built in this Node-only environment'); return; }
  const preset = createUsbMcu4LayerPreset();
  assert.equal(preset.board.stackup.layer_count, 4);
  assert.ok(getAbsolutePads(preset.footprints[0]).length === 16);

  const resp = await dispatchWasm({
    kind: 'pcbManufacture',
    assembly: preset,
    includeZipBase64: true,
  });
  assert.equal(resp.admitted, true, resp.reason ?? 'expected admitted');
  assert.equal(resp.data.bundle.signoffPass, true, JSON.stringify(resp.data.bundle.drc));
  assert.ok(resp.data.zipBytes > 4000);
  const zipStr = Buffer.from(resp.data.zipBase64, 'base64').toString('latin1');
  assert.ok(zipStr.includes('EP_USB_MCU_4L.GTL'));
  assert.ok(zipStr.includes('EP_USB_MCU_4L.GTP'));
  assert.ok(zipStr.includes('EP_USB_MCU_4L-BOM.csv'));

  // Schematic -> 2-layer PCB forward annotation
  const fromSch = buildPcbFromSchematicNetlist({
    components: [
      { id: 'r1', kind: 'resistor', label: 'R1', valueOhm: 1000, netA: 'vdd', netB: 'n1' },
      { id: 'd1', kind: 'led', label: 'D1', netA: 'n1', netB: 'gnd' },
    ],
  });
  const schResp = await dispatchWasm({ kind: 'pcbManufacture', assembly: fromSch, includeZipBase64: false });
  assert.equal(schResp.admitted, true);
  assert.equal(schResp.data.bundle.signoffPass, true);

  // Verify frontend wiring across BoardStudio, PcbEditorPanel, and BayBoard
  const bs = readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'ui', 'board', 'BoardStudio.tsx'), 'utf8');
  const bay = readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'bays', 'bayBoard.ts'), 'utf8');
  assert.ok(bs.includes('<PcbEditorPanel'));
  assert.ok(bay.includes('syncPcbAssembly') && bay.includes('ep:pcb-layout-sync'));
});

test('Wave 2B: revision hash invalidates on edit, refdes allocation is collision-safe after deletion, and maxVoltageV derives from net/supply', async () => {
  const model = await import('../apps/electrophysics-3d/src/bays/board/pcbLayoutModel.mjs');
  const asm = model.createUsbMcu4LayerPreset();

  // 1. Revision hash is deterministic and changes on any board mutation
  const rev1 = model.computePcbRevisionHash(asm);
  const rev1Copy = model.computePcbRevisionHash(structuredClone(asm));
  assert.equal(rev1, rev1Copy);
  const edited = structuredClone(asm);
  edited.footprints[0].x_mm += 0.5;
  const rev2 = model.computePcbRevisionHash(edited);
  assert.notEqual(rev1, rev2);

  // 2. Collision-safe refdes after deleting R1 when R2 exists
  const fps = [{ refdes: 'R2' }, { refdes: 'C1' }];
  assert.equal(model.nextUniqueRefdes(fps, 'R'), 'R3');
  assert.equal(model.nextUniqueRefdes(fps, 'C'), 'C2');
  assert.equal(model.nextUniqueRefdes(fps, 'U'), 'U1');

  // 3. Derived maxVoltageV reflects net rails, existing segments, GND, and board supply
  assert.equal(model.deriveNetMaxVoltageV('GND', asm, 12.0), 0.0);
  assert.equal(model.deriveNetMaxVoltageV('3V3', asm, 12.0), 3.3);
  assert.equal(model.deriveNetMaxVoltageV('VBUS', asm, 12.0), 5.0);
  assert.equal(model.deriveNetMaxVoltageV('PWR_12V', asm, 3.3), 12.0);
  assert.equal(model.deriveNetMaxVoltageV('CUSTOM_SIG', asm, 3.3), 3.3);
});