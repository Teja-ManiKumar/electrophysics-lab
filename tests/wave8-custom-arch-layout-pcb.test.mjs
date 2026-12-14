import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import {
  CUSTOM_ARCH_PRESETS,
  FREEFORM_LAYOUT_PRESETS,
  validateCustomArchDraft,
  validateFreeformLayoutDraft,
} from '../apps/electrophysics-3d/src/bays/chip/customArchAndLayoutModel.mjs';
import {
  HIERARCHICAL_PCB_PRESETS,
  validateHierarchicalPcbDraft,
} from '../apps/electrophysics-3d/src/bays/board/hierarchicalPcbSystemModel.mjs';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const wasmPath = path.join(repoRoot, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');
const encoder = new TextEncoder();
const decoder = new TextDecoder();

let cachedExp = null;
async function dispatchWasm(payload, workspaceId = 'chip') {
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
    requestId: 'wave8-' + payload.kind,
    workspaceId,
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

test('Wave 8B (Sec. 5 & 6): client validators accept all presets and reject malformed drafts fail-closed', () => {
  for (const p of Object.values(CUSTOM_ARCH_PRESETS)) {
    const r = validateCustomArchDraft(p.request);
    assert.equal(r.valid, true, `CustomArch preset ${p.id}: ${r.errors.join('; ')}`);
  }
  for (const p of Object.values(FREEFORM_LAYOUT_PRESETS)) {
    const r = validateFreeformLayoutDraft(p.request);
    assert.equal(r.valid, true, `FreeformLayout preset ${p.id}: ${r.errors.join('; ')}`);
  }
  for (const p of Object.values(HIERARCHICAL_PCB_PRESETS)) {
    const r = validateHierarchicalPcbDraft(p.request);
    assert.equal(r.valid, true, `HierarchicalPCB preset ${p.id}: ${r.errors.join('; ')}`);
  }

  const badArch = validateCustomArchDraft({
    isa: {
      name: 'BAD',
      wordBits: 12,
      regCount: 1,
      instructions: [
        { mnemonic: 'ADD', opcode: 1, semantics: 'add' },
        { mnemonic: 'SUB', opcode: 1, semantics: 'sub' },
      ],
    },
    assembly: '',
  });
  assert.equal(badArch.valid, false);
  assert.ok(badArch.errors.some((e) => e.includes('Duplicate opcode')));

  const badLayout = validateFreeformLayoutDraft({
    cellName: 'too_small',
    devices: [{ name: 'M1', channel: 'NMOS', gate: 'A', src: 'VSS', drn: 'Y', wNm: 100, lNm: 90 }],
  });
  assert.equal(badLayout.valid, false);
  assert.ok(badLayout.errors.some((e) => e.includes('>= 150 nm')));

  const badPcb = validateHierarchicalPcbDraft({
    rootSheetId: 'missing',
    sheets: [{ id: 'top', title: 'Top', components: [] }],
    outline: { verticesMm: [[0, 0], [10, 0]] },
    stackup: [
      { name: 'F.Cu', kind: 'copper', thicknessUm: 35 },
      { name: 'In1.Cu', kind: 'copper', thicknessUm: 17.5 },
      { name: 'B.Cu', kind: 'copper', thicknessUm: 35 },
    ],
  });
  assert.equal(badPcb.valid, false);
  assert.ok(badPcb.errors.some((e) => e.includes('even copper layer count')));
});

test('Wave 8B (Sec. 5): live WASM customArchSim runs custom ISAs, forwarding stalls, breakpoints & floorplan checks', async (t) => {
  if (!existsSync(wasmPath)) {
    t.skip('ep_kernel_wasm.wasm not present');
    return;
  }

  const risc = await dispatchWasm({
    kind: 'customArchSim',
    ...CUSTOM_ARCH_PRESETS.ep_risc16_sum.request,
  });
  assert.equal(risc.admitted, true, risc.reason || 'EP-RISC16 refused');
  assert.equal(risc.data.halted, true);
  assert.equal(risc.data.registers[1], 55);
  assert.equal(risc.data.registers[3], 55);
  assert.equal(risc.data.nonZeroRam['4'], 55);
  assert.equal(risc.data.floorplan.clean, true);

  // Disabling forwarding increases RAW data-hazard stall cycles while computing the same result
  const noFwdReq = structuredClone(CUSTOM_ARCH_PRESETS.ep_risc16_sum.request);
  noFwdReq.isa.forwarding = false;
  const noFwd = await dispatchWasm({ kind: 'customArchSim', ...noFwdReq });
  assert.equal(noFwd.admitted, true);
  assert.equal(noFwd.data.registers[1], 55);
  assert.ok(noFwd.data.stallCycles > risc.data.stallCycles);

  // Breakpoint halts execution mid-program and flags breakpointHit
  const bpReq = structuredClone(CUSTOM_ARCH_PRESETS.ep_risc16_sum.request);
  bpReq.breakpoints = [2];
  const bpResp = await dispatchWasm({ kind: 'customArchSim', ...bpReq });
  assert.equal(bpResp.admitted, true);
  assert.equal(bpResp.data.halted, false);
  assert.ok(bpResp.data.haltReason.includes('BREAKPOINT'));
  assert.equal(bpResp.data.debugTrace[bpResp.data.debugTrace.length - 1].breakpointHit, true);

  // Custom DSP-32 dot product preset -> 168
  const dsp = await dispatchWasm({
    kind: 'customArchSim',
    ...CUSTOM_ARCH_PRESETS.dsp_mac32_custom.request,
  });
  assert.equal(dsp.admitted, true, dsp.reason || 'EP-DSP32 refused');
  assert.equal(dsp.data.registers[4], 168);
  assert.equal(dsp.data.nonZeroRam['0'], 168);

  // Overlapping die blocks must flag floorplan violation
  const overlapReq = structuredClone(CUSTOM_ARCH_PRESETS.ep_risc16_sum.request);
  overlapReq.floorplan.blocks[1].xMm = 0.5;
  const overlapResp = await dispatchWasm({ kind: 'customArchSim', ...overlapReq });
  assert.equal(overlapResp.admitted, true);
  assert.equal(overlapResp.data.floorplan.clean, false);
  assert.ok(overlapResp.data.floorplan.violations.some((v) => v.includes('overlap')));
});

test('Wave 8B (Sec. 5): live WASM freeformLayoutSim compiles all 4 CMOS presets to clean SKY130A DRC/LVS/RCX/GDSII', async (t) => {
  if (!existsSync(wasmPath)) {
    t.skip('ep_kernel_wasm.wasm not present');
    return;
  }

  for (const preset of Object.values(FREEFORM_LAYOUT_PRESETS)) {
    const resp = await dispatchWasm({
      kind: 'freeformLayoutSim',
      ...preset.request,
    });
    assert.equal(resp.admitted, true, `Preset ${preset.id} refused: ${resp.reason}`);
    assert.equal(resp.data.drc.clean, true, `Preset ${preset.id} DRC: ${JSON.stringify(resp.data.drc.violations)}`);
    assert.equal(resp.data.lvs.clean, true, `Preset ${preset.id} LVS: ${JSON.stringify(resp.data.lvs)}`);
    assert.equal(resp.data.signoffPassed, true, `Preset ${preset.id} signoff failed`);
    assert.ok(resp.data.gdsByteLen > 200);
    assert.equal(resp.data.gdsSha256.length, 64);
    assert.ok(resp.data.extractedSpice.includes('.SUBCKT') || resp.data.extractedSpice.includes('MN'));
  }

  // Manual mask edit injecting sub-minimum Met1 width fails DRC fail-closed
  const defectReq = structuredClone(FREEFORM_LAYOUT_PRESETS.cmos_inv_freeform.request);
  defectReq.extraRects.push({
    layer: 'MET1',
    rect: { x0: 0, y0: 0, x1: 80, y1: 80 },
  });
  const defectResp = await dispatchWasm({ kind: 'freeformLayoutSim', ...defectReq });
  assert.equal(defectResp.admitted, true);
  assert.equal(defectResp.data.drc.clean, false);
  assert.equal(defectResp.data.signoffPassed, false);
});

test('Wave 8B (Sec. 6): live WASM hierarchicalPcbSystemSim verifies multi-sheet flattening, 6L/8L stackups, diff-pair meanders & 3D system enclosure', async (t) => {
  if (!existsSync(wasmPath)) {
    t.skip('ep_kernel_wasm.wasm not present');
    return;
  }

  const usbResp = await dispatchWasm(
    { kind: 'hierarchicalPcbSystemSim', ...HIERARCHICAL_PCB_PRESETS.usb_6layer_l_board.request },
    'board',
  );
  assert.equal(usbResp.admitted, true, usbResp.reason || 'USB 6L refused');
  assert.equal(usbResp.data.signoffPassed, true, JSON.stringify(usbResp.data));
  assert.equal(usbResp.data.copperLayerCount, 6);
  assert.ok(usbResp.data.flattenedComponents.some((c) => c.fullRefdes === 'U_PWR/U_REG'));
  assert.ok(usbResp.data.footprintKicadMods.fp_usbc.includes('(footprint "USB_C_CUSTOM_6L"'));
  assert.equal(usbResp.data.diffPairResults[0].lengthMatched, true);
  assert.ok(usbResp.data.diffPairResults[0].meanderBumps >= 1);
  assert.ok(usbResp.data.diffPairResults[0].zDiffOhm > 40 && usbResp.data.diffPairResults[0].zDiffOhm < 140);
  assert.equal(usbResp.data.systemAssembly.clean, true);
  assert.ok(usbResp.data.systemAssembly.maxHarnessDropV > 0);

  const bpResp = await dispatchWasm(
    { kind: 'hierarchicalPcbSystemSim', ...HIERARCHICAL_PCB_PRESETS.dual_channel_8layer_backplane.request },
    'board',
  );
  assert.equal(bpResp.admitted, true, bpResp.reason || '8L backplane refused');
  assert.equal(bpResp.data.signoffPassed, true);
  assert.equal(bpResp.data.copperLayerCount, 8);
  assert.ok(bpResp.data.flattenedComponents.some((c) => c.fullRefdes === 'CH_A/R_TERM'));
  assert.ok(bpResp.data.flattenedComponents.some((c) => c.fullRefdes === 'CH_B/R_TERM'));
  assert.equal(bpResp.data.diffPairResults.length, 2);

  // Cyclic sheet reference must be refused fail-closed
  const cycReq = structuredClone(HIERARCHICAL_PCB_PRESETS.usb_6layer_l_board.request);
  cycReq.sheets[1].subsheets.push({ instanceName: 'BAD_LOOP', sheetId: 'top', portMap: {} });
  const cycResp = await dispatchWasm({ kind: 'hierarchicalPcbSystemSim', ...cycReq }, 'board');
  assert.equal(cycResp.admitted, false);
  assert.ok((cycResp.reason || '').includes('cyclic'));

  // 3D board collision in enclosure must fail system signoff
  const colReq = structuredClone(HIERARCHICAL_PCB_PRESETS.usb_6layer_l_board.request);
  colReq.systemAssembly.boards[1].offsetMm = [20.0, 10.0, 2.0];
  const colResp = await dispatchWasm({ kind: 'hierarchicalPcbSystemSim', ...colReq }, 'board');
  assert.equal(colResp.admitted, true);
  assert.equal(colResp.data.systemAssembly.clean, false);
  assert.equal(colResp.data.signoffPassed, false);
});