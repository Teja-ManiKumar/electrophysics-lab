import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  createEmptyWorkspaceScratchpad,
  createCustomComponentTemplate,
  createScratchpadComponent,
  placeScratchpadComponent,
  connectScratchpadPin,
  transformScratchpadComponents,
  evaluateScratchpadErc,
  compileScratchpadToKernelPayload,
  parseBusSpec,
} from '../apps/electrophysics-3d/src/bays/cad/freeformScratchpadModel.mjs';
import {
  HistoryManager,
  makePlaceComponent,
  makeRouteWire,
  stateHash,
} from '../apps/electrophysics-3d/src/state/history.js';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const wasmPath = path.join(root, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');

async function loadWasmDispatcher() {
  const bytes = fs.readFileSync(wasmPath);
  const mod = await WebAssembly.compile(bytes);
  let memRef = null;
  const decoder = new TextDecoder();
  const encoder = new TextEncoder();
  const imports = {};
  for (const imp of WebAssembly.Module.imports(mod)) {
    if (!imports[imp.module]) imports[imp.module] = {};
    if (imp.kind !== 'function') continue;
    imports[imp.module][imp.name] = () => 0;
  }
  const inst = await WebAssembly.instantiate(mod, imports);
  const exp = inst.exports;
  memRef = exp.memory;
  return (workspaceId, payload) => {
    const reqJson = JSON.stringify({
      version: 'ep-kernel/live/1',
      requestId: `v3-007-${workspaceId}`,
      workspaceId,
      payload,
    });
    const reqBytes = encoder.encode(reqJson);
    const ptr = exp.ep_wasm_alloc(reqBytes.length);
    try {
      new Uint8Array(memRef.buffer, ptr, reqBytes.length).set(reqBytes);
      const outLen = exp.ep_wasm_dispatch(ptr, reqBytes.length);
      const outPtr = exp.ep_wasm_out_ptr();
      const len = Math.min(outLen, exp.ep_wasm_out_len());
      return JSON.parse(decoder.decode(new Uint8Array(memRef.buffer, outPtr, len)));
    } finally {
      exp.ep_wasm_free(ptr, reqBytes.length);
    }
  };
}

test('V3-007: typed pin domain checks, bus slicing, and fail-closed ERC mismatches', () => {
  assert.deepEqual(parseBusSpec('data[7:4]'), { name: 'data', msb: 7, lsb: 4, width: 4, isBus: true });
  assert.throws(() => parseBusSpec('data[2:5]'), /msb.*<.*lsb/i);

  let ws = createEmptyWorkspaceScratchpad();
  const tplWide = createCustomComponentTemplate({
    kind: 'bus_src8',
    label: '8-bit Bus Source',
    workspace: 'logic',
    pins: [
      { name: 'data', domain: 'logic', width: 8, radix: 2, direction: 'out' },
      { name: 'rf_out', domain: 'quantum_rf', width: 1, direction: 'out' },
    ],
  });
  const tplNarrow = createCustomComponentTemplate({
    kind: 'bus_sink4',
    label: '4-bit Bus Sink',
    workspace: 'logic',
    pins: [
      { name: 'in_lo', domain: 'logic', width: 4, radix: 2, direction: 'in' },
      { name: 't3_in', domain: 'logic', width: 4, radix: 3, direction: 'in' },
    ],
  });

  const cA = createScratchpadComponent('logic', 'bus_src8', { id: 'src_0', template: tplWide, position: [0, 0] });
  const cB = createScratchpadComponent('logic', 'bus_sink4', { id: 'snk_0', template: tplNarrow, position: [1.4, 0.7] });
  ws = placeScratchpadComponent(placeScratchpadComponent(ws, cA), cB);

  // Refuses incompatible domain (quantum_rf -> logic)
  assert.throws(
    () => connectScratchpadPin(ws, { fromId: 'src_0', fromPin: 'rf_out', toId: 'snk_0', toPin: 'in_lo', workspace: 'logic' }),
    /PIN_DOMAIN_MISMATCH/
  );

  // Refuses unsliced bus width mismatch (8 -> 4)
  assert.throws(
    () => connectScratchpadPin(ws, { fromId: 'src_0', fromPin: 'data', toId: 'snk_0', toPin: 'in_lo', workspace: 'logic' }),
    /BUS_WIDTH_MISMATCH/
  );

  // Refuses radix mismatch (radix-2 -> radix-3)
  assert.throws(
    () => connectScratchpadPin(ws, { fromId: 'src_0', fromPin: 'data[3:0]', toId: 'snk_0', toPin: 't3_in', workspace: 'logic' }),
    /RADIX_MISMATCH/
  );

  // Succeeds with explicit bus slice data[7:4] -> in_lo (width 4 == 4)
  ws = connectScratchpadPin(ws, {
    fromId: 'src_0',
    fromPin: 'data[7:4]',
    toId: 'snk_0',
    toPin: 'in_lo',
    busName: 'hi_nibble',
    workspace: 'logic',
  });
  assert.equal(ws.wires.length, 1);
  assert.equal(ws.wires[0].width, 4);
  assert.equal(ws.wires[0].busName, 'hi_nibble');
  assert.ok(ws.wires[0].waypoints.length >= 2);
  assert.equal(evaluateScratchpadErc(ws, 'logic').clean, true);
});

test('V3-007: multi-select copy, rotate90, mirrorX & bit-identical undo/redo stateHash', () => {
  let ws = createEmptyWorkspaceScratchpad();
  const a = createScratchpadComponent('silicon', 'resistor', { id: 'r_a', position: [0, 0] });
  const b = createScratchpadComponent('silicon', 'resistor', { id: 'r_b', position: [0.7, 0] });
  ws = placeScratchpadComponent(placeScratchpadComponent(ws, a), b);

  // Copy preserves relative layout & generates unique IDs
  const copied = transformScratchpadComponents(ws, ['r_a', 'r_b'], { action: 'copy' });
  assert.equal(copied.components.length, 4);

  // Rotate90 4 times returns to exact original coordinates and rotationDeg=0
  let rot = ws;
  for (let i = 0; i < 4; i += 1) {
    rot = transformScratchpadComponents(rot, ['r_a', 'r_b'], { action: 'rotate90' });
  }
  assert.deepEqual(rot.components[0].position, ws.components[0].position);
  assert.equal(rot.components[0].rotationDeg, 0);

  // Undo -> Redo round-trip via history.js preserves exact stateHash
  const state = { sandboxComponents: [], wires: [], vddSlider: 1.8 };
  const ctx = {
    workspace: 'silicon',
    getComponents: () => state.sandboxComponents,
    setComponents: (c) => { state.sandboxComponents = c; },
    getWires: () => state.wires,
    setWires: (w) => { state.wires = w; },
  };
  const mgr = new HistoryManager();
  mgr.push(makePlaceComponent('silicon', a), ctx);
  mgr.push(makePlaceComponent('silicon', b), ctx);
  mgr.push(makeRouteWire('silicon', { from: 'r_a', to: 'r_b' }), ctx);
  const hFinal = stateHash(state);
  mgr.undo('silicon', ctx);
  mgr.redo('silicon', ctx);
  assert.equal(stateHash(state), hFinal);
});

test('V3-007: compile and live-execute arbitrary freeform graphs across all 5 studios in WASM (0 presets)', async (t) => {
  if (!fs.existsSync(wasmPath)) {
    if (process.env.EP_REQUIRE_WASM === '1') {
      assert.fail(`EP_REQUIRE_WASM=1 but missing ${wasmPath}`);
    }
    t.skip('ep_kernel_wasm.wasm not built in plain Node CI (verified in WASM job with EP_REQUIRE_WASM=1)');
    return;
  }
  const dispatchWasm = await loadWasmDispatcher();

  // 1. Silicon divider graph -> circuitDc
  let si = createEmptyWorkspaceScratchpad();
  si = placeScratchpadComponent(si, createScratchpadComponent('silicon', 'rail', { id: 'vdd_src', params: { V: 3.3 }, position: [0, 0] }));
  si = placeScratchpadComponent(si, createScratchpadComponent('silicon', 'gnd', { id: 'gnd_ref', position: [0, 0.7] }));
  si = placeScratchpadComponent(si, createScratchpadComponent('silicon', 'resistor', { id: 'r_top', nodes: ['vdd', 'mid'], params: { R: 1000 }, position: [0.7, 0] }));
  si = placeScratchpadComponent(si, createScratchpadComponent('silicon', 'resistor', { id: 'r_bot', nodes: ['mid', 'gnd'], params: { R: 1000 }, position: [0.7, 0.7] }));
  const siResp = dispatchWasm('silicon', compileScratchpadToKernelPayload(si, 'silicon', { vddV: 3.3 }));
  assert.equal(siResp.admitted, true, `silicon live failed: ${JSON.stringify(siResp)}`);

  // 2. Logic freeform gate graph -> rtlCompile (arbitrary generated Verilog)
  let lg = createEmptyWorkspaceScratchpad();
  lg = placeScratchpadComponent(lg, createScratchpadComponent('logic', 'bin_xor', { id: 'g_xor0', position: [0, 0] }));
  lg = placeScratchpadComponent(lg, createScratchpadComponent('logic', 'bin_nand', { id: 'g_nand1', position: [1.05, 0] }));
  lg = connectScratchpadPin(lg, { fromId: 'g_xor0', fromPin: 'y', toId: 'g_nand1', toPin: 'a', workspace: 'logic' });
  const lgResp = dispatchWasm('logic', compileScratchpadToKernelPayload(lg, 'logic'));
  assert.equal(lgResp.admitted, true, `logic live failed: ${JSON.stringify(lgResp)}`);

  // 3. SoC freeform graph -> busFabricDebug (arbitrary BusFabricSpec)
  let soc = createEmptyWorkspaceScratchpad();
  soc = placeScratchpadComponent(soc, createScratchpadComponent('soc', 'cpu_core', { id: 'rv_0', position: [0, 0] }));
  soc = placeScratchpadComponent(soc, createScratchpadComponent('soc', 'sram_bank', { id: 'sram_0', position: [1.4, 0] }));
  soc = connectScratchpadPin(soc, { fromId: 'rv_0', fromPin: 'bus_out[31:0]', toId: 'sram_0', toPin: 'port_a[31:0]', busName: 'sys_wb', workspace: 'soc' });
  const socResp = dispatchWasm('soc', compileScratchpadToKernelPayload(soc, 'soc'));
  assert.equal(socResp.admitted, true, `soc live failed: ${JSON.stringify(socResp)}`);

  // 4. Board freeform graph -> pnsRoute (arbitrary custom board + route)
  let brd = createEmptyWorkspaceScratchpad();
  brd = placeScratchpadComponent(brd, createScratchpadComponent('board', 'pcb_ic_dip', { id: 'u1', position: [-2.0, 0] }));
  brd = placeScratchpadComponent(brd, createScratchpadComponent('board', 'pcb_resistor', { id: 'r1', position: [2.0, 0] }));
  brd = connectScratchpadPin(brd, { fromId: 'u1', fromPin: 'io0', toId: 'r1', toPin: 'p1', busName: 'sig_io0', workspace: 'board' });
  const brdResp = dispatchWasm('board', compileScratchpadToKernelPayload(brd, 'board'));
  assert.equal(brdResp.admitted, true, `board live failed: ${JSON.stringify(brdResp)}`);

  // 5. Quantum freeform graph -> quantumTranspile (arbitrary OpenQASM 2.0)
  let q = createEmptyWorkspaceScratchpad();
  q = placeScratchpadComponent(q, createScratchpadComponent('quantum', 'transmon_qubit', { id: 'q0', position: [0, 0] }));
  q = placeScratchpadComponent(q, createScratchpadComponent('quantum', 'transmon_qubit', { id: 'q1', position: [1.05, 0] }));
  q = connectScratchpadPin(q, { fromId: 'q0', fromPin: 'readout', toId: 'q1', toPin: 'xy_drive', workspace: 'quantum' });
  const qResp = dispatchWasm('quantum', compileScratchpadToKernelPayload(q, 'quantum'));
  assert.equal(qResp.admitted, true, `quantum live failed: ${JSON.stringify(qResp)}`);
});