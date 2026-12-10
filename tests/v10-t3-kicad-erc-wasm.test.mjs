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
test('v10.0 Track 3: third-party KiCad 7/8 .kicad_pcb fixture (multi-line properties, fp_text, uuid, Edge.Cuts outline) imports cleanly', async (t) => {
  if (!existsSync(wasmPath)) { t.skip('ep_kernel_wasm.wasm not built in this Node-only environment'); return; }
  const thirdPartyKicad8 = `(kicad_pcb
  (version 20240108)
  (generator "pcbnew")
  (generator_version "8.0")
  (general (thickness 1.6))
  (layers
    (0 "F.Cu" signal)
    (31 "B.Cu" signal)
    (44 "Edge.Cuts" user)
  )
  (net 0 "")
  (net 1 "VDD")
  (net 2 "LED_A")
  (net 3 "GND")
  (gr_rect (start 0 0) (end 42.5 28.0) (layer "Edge.Cuts") (width 0.15))
  (footprint "Resistor_SMD:R_0805_2012Metric"
    (layer "F.Cu")
    (at 12.5 14.0 90)
    (property "Reference" "R10"
      (at 0 -1.65 0)
      (layer "F.SilkS")
    )
    (property "Value" "330R"
      (at 0 1.65 0)
      (layer "F.Fab")
    )
    (pad "1" smd roundrect (at -0.95 0) (size 1.0 1.3) (layers "F.Cu" "F.Paste" "F.Mask") (net 1 "VDD"))
    (pad "2" smd roundrect (at 0.95 0) (size 1.0 1.3) (layers "F.Cu" "F.Paste" "F.Mask") (net 2 "LED_A"))
  )
  (footprint "LED_SMD:LED_0603_1608Metric"
    (layer "B.Cu")
    (at 24.0 14.0 0)
    (fp_text reference "D1" (at 0 -1.2 0) (layer "B.SilkS"))
    (fp_text value "GREEN" (at 0 1.2 0) (layer "B.Fab"))
    (pad "1" smd rect (at -0.75 0) (size 0.8 0.8) (layers "B.Cu" "B.Paste" "B.Mask") (net 2 "LED_A"))
    (pad "2" smd rect (at 0.75 0) (size 0.8 0.8) (layers "B.Cu" "B.Paste" "B.Mask") (net 3 "GND"))
  )
  (segment (start 12.5 14.95) (end 23.25 14.0) (width 0.25) (layer "F.Cu") (net 2) (uuid "a1b2c3d4-0001"))
  (via (at 23.25 14.0) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net 2) (uuid "a1b2c3d4-0002"))
  (zone (net 3) (net_name "GND") (layer "B.Cu") (uuid "a1b2c3d4-0003") (clearance 0.25) (polygon (pts (xy 1.0 1.0) (xy 41.5 1.0) (xy 41.5 27.0) (xy 1.0 27.0))))
)
`;
  const imp = await dispatchWasm({
    kind: 'pcbKicadRoundtrip',
    mode: 'import',
    kicadPcb: thirdPartyKicad8,
    boardName: 'third_party_kicad8',
  });
  assert.equal(imp.admitted, true, imp.reason ?? 'third-party KiCad 8 import failed');
  const asm = imp.data.assembly;
  assert.equal(asm.board.width_mm, 42.5);
  assert.equal(asm.board.height_mm, 28.0);
  assert.equal(asm.footprints.length, 2);
  assert.equal(asm.footprints[0].refdes, 'R10');
  assert.equal(asm.footprints[0].value, '330R');
  assert.equal(asm.footprints[1].refdes, 'D1');
  assert.equal(asm.footprints[1].value, 'GREEN');
  assert.equal(asm.footprints[1].bottom_side, true);
  assert.equal(asm.board.segments.length, 1);
  assert.equal(asm.board.segments[0].id, 'a1b2c3d4-0001');
  assert.equal(asm.board.segments[0].net, 'LED_A');
  assert.equal(asm.board.vias.length, 1);
  assert.equal(asm.board.vias[0].id, 'a1b2c3d4-0002');
  assert.equal(asm.pours.length, 1);
  assert.equal(asm.pours[0].net, 'GND');
});