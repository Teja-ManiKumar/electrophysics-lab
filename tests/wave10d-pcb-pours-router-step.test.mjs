import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  TRACK10D_DUMP_SCHEMA,
  verifyWave10dDumpSeal,
} from '../scripts/v4-oracles/track10d-pcb-step-oracle.mjs';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, '..');
const wasmPath = path.join(repoRoot, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');

let cachedWasm = null;
async function loadWasmDispatcher() {
  if (cachedWasm) return cachedWasm;
  const enc = new TextEncoder();
  const dec = new TextDecoder();
  const mod = await WebAssembly.compile(readFileSync(wasmPath));
  let mem = null;
  const imports = {};
  for (const imp of WebAssembly.Module.imports(mod)) {
    if (!imports[imp.module]) imports[imp.module] = {};
    if (imp.kind !== 'function') continue;
    imports[imp.module][imp.name] = imp.name.includes('wbindgen_throw')
      ? (ptr, len) => { throw new Error(dec.decode(new Uint8Array(mem.buffer, ptr, len))); }
      : () => 0;
  }
  const inst = await WebAssembly.instantiate(mod, imports);
  mem = inst.exports.memory;
  const exp = inst.exports;
  cachedWasm = (payload, workspaceId = 'pcb') => {
    const reqBytes = enc.encode(JSON.stringify({
      version: 'ep-kernel/live/1',
      requestId: 'wave10d-' + payload.kind,
      workspaceId,
      payload,
    }));
    const ptr = exp.ep_wasm_alloc(reqBytes.length);
    try {
      new Uint8Array(exp.memory.buffer, ptr, reqBytes.length).set(reqBytes);
      const outLen = exp.ep_wasm_dispatch(ptr, reqBytes.length);
      const outPtr = exp.ep_wasm_out_ptr();
      const len = Math.min(outLen, exp.ep_wasm_out_len());
      return JSON.parse(dec.decode(new Uint8Array(exp.memory.buffer, outPtr, len)));
    } finally {
      exp.ep_wasm_free(ptr, reqBytes.length);
    }
  };
  return cachedWasm;
}

test('Wave 10D: verifyWave10dDumpSeal accepts valid seal and detects 1-byte tamper', () => {
  const cleanPcb = '(kicad_pcb (version 20221018))\n';
  const cleanSch = '(kicad_sch (version 20231120))\n';
  const stepText = 'ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\nENDSEC;\nEND-ISO-10303-21;\n';
  const shortPcb = '(kicad_pcb (version 20221018) (segment))\n';

  const payloadJson = JSON.stringify({
    cleanBoard: {
      id: 'clean',
      kicadPcb: cleanPcb,
      kicadPcbSha256: createHash('sha256').update(cleanPcb).digest('hex'),
      kicadSch: cleanSch,
      kicadSchSha256: createHash('sha256').update(cleanSch).digest('hex'),
      stepText,
      stepSha256: createHash('sha256').update(stepText).digest('hex'),
    },
    shortNegCtrl: {
      id: 'short',
      kicadPcb: shortPcb,
      kicadPcbSha256: createHash('sha256').update(shortPcb).digest('hex'),
    },
  });
  const sha = createHash('sha256').update(payloadJson).digest('hex');

  const valid = JSON.stringify({
    schema: TRACK10D_DUMP_SCHEMA,
    crateName: 'ep-pcb',
    payloadJson,
    payloadSha256: sha,
  });
  assert.equal(verifyWave10dDumpSeal(valid).ok, true);

  const tampered = JSON.stringify({
    schema: TRACK10D_DUMP_SCHEMA,
    crateName: 'ep-pcb',
    payloadJson: payloadJson.replace('clean', 'dirty'),
    payloadSha256: sha,
  });
  assert.equal(verifyWave10dDumpSeal(tampered).ok, false);
});

test('Wave 10D WASM: pcbAstarRoute, pcbBooleanPour, pcbStepRoundtrip & pcbKicadSchRoundtrip execute end-to-end', async (t) => {
  if (!existsSync(wasmPath)) {
    t.skip('ep_kernel_wasm.wasm not present');
    return;
  }
  const call = await loadWasmDispatcher();

  const assembly = {
    board: {
      name: 'wasm_w10d_test',
      width_mm: 40,
      height_mm: 30,
      stackup: {
        name: 'FR4-4L-1oz-1.6mm',
        layer_count: 4,
        board_thickness_mm: 1.6,
        outer_dielectric_h_mm: 0.2,
        outer_copper_um: 35.0,
        inner_copper_um: 17.5,
        er: 4.4,
        tan_delta: 0.02,
        via_plating_um: 25.0,
        tg_c: 130.0,
      },
      segments: [],
      vias: [
        { id: 'v1', net: 'GND', x_mm: 6.0, y_mm: 6.0, drill_mm: 0.3, pad_diameter_mm: 0.6 },
      ],
    },
    footprints: [
      {
        refdes: 'R1',
        value: '10k',
        mpn: 'RC0805',
        package: 'Smd0805',
        x_mm: 12.0,
        y_mm: 15.0,
        rotation_deg: 0,
        bottom_side: false,
        courtyard_w_mm: 3.2,
        courtyard_h_mm: 1.8,
        local_pads: [
          { pin: '1', kind: 'Smd', shape: 'Rect', x_mm: -0.95, y_mm: 0, width_mm: 1.0, height_mm: 1.3, drill_mm: 0 },
          { pin: '2', kind: 'Smd', shape: 'Rect', x_mm: 0.95, y_mm: 0, width_mm: 1.0, height_mm: 1.3, drill_mm: 0 },
        ],
        local_silk: [],
        pin_nets: { '1': 'GND', '2': 'SIG_1' },
      },
      {
        refdes: 'R2',
        value: '10k',
        mpn: 'RC0805',
        package: 'Smd0805',
        x_mm: 26.0,
        y_mm: 15.0,
        rotation_deg: 0,
        bottom_side: false,
        courtyard_w_mm: 3.2,
        courtyard_h_mm: 1.8,
        local_pads: [
          { pin: '1', kind: 'Smd', shape: 'Rect', x_mm: -0.95, y_mm: 0, width_mm: 1.0, height_mm: 1.3, drill_mm: 0 },
          { pin: '2', kind: 'Smd', shape: 'Rect', x_mm: 0.95, y_mm: 0, width_mm: 1.0, height_mm: 1.3, drill_mm: 0 },
        ],
        local_silk: [],
        pin_nets: { '1': 'SIG_1', '2': 'GND' },
      },
    ],
    pours: [
      {
        id: 'gnd_pour',
        net: 'GND',
        layer: 'BCu',
        x0_mm: 1.0,
        y0_mm: 1.0,
        x1_mm: 39.0,
        y1_mm: 29.0,
        clearance_mm: 0.25,
        thermal_spoke_width_mm: 0.3,
        thermal_gap_mm: 0.25,
        solid_connect: false,
      },
    ],
  };

  // 1. Multi-layer A* rip-up-and-reroute.
  const routeResp = call({ kind: 'pcbAstarRoute', assembly, mergeIntoAssembly: true });
  assert.equal(routeResp.admitted, true, `pcbAstarRoute failed: ${routeResp.reason}`);
  assert.equal(routeResp.data.report.unroutedAirwires, 0);
  assert.ok(routeResp.data.report.segmentsAdded >= 1);

  // 2. 2D polygon boolean copper pour.
  const pourResp = call({
    kind: 'pcbBooleanPour',
    assembly: routeResp.data.routedAssembly,
  });
  assert.equal(pourResp.admitted, true, `pcbBooleanPour failed: ${pourResp.reason}`);
  assert.ok(pourResp.data.totalSurvivingAreaMm2 > 100);
  assert.ok(pourResp.data.pours[0].islands.length >= 1);

  // 3. Sandboxed ISO-10303-21 STEP round-trip & fail-closed refusal.
  const stepResp = call({
    kind: 'pcbStepRoundtrip',
    assembly: routeResp.data.routedAssembly,
  });
  assert.equal(stepResp.admitted, true, `pcbStepRoundtrip failed: ${stepResp.reason}`);
  assert.equal(stepResp.data.parsed.solidCount, 3);
  assert.equal(stepResp.data.parsed.faceCount, 18);

  const badStep = call({ kind: 'pcbStepRoundtrip', stepText: 'NOT_A_STEP_FILE' });
  assert.equal(badStep.admitted, false);

  // 4. Lossless KiCad 8 .kicad_sch round-trip.
  const schResp = call({
    kind: 'pcbKicadSchRoundtrip',
    schematic: {
      title: 'WasmTest',
      symbols: [
        { libId: 'Device:R', refdes: 'R1', value: '10k', xMm: 50, yMm: 40, rotationDeg: 0 },
      ],
      wires: [{ x1Mm: 50, y1Mm: 40, x2Mm: 70, y2Mm: 40 }],
      labels: [{ text: 'SIG_1', xMm: 60, yMm: 40 }],
    },
  });
  assert.equal(schResp.admitted, true, `pcbKicadSchRoundtrip failed: ${schResp.reason}`);
  assert.equal(schResp.data.losslessVerified, true);
});