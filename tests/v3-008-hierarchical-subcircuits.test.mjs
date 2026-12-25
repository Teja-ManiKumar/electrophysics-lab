import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  createEmptyWorkspaceScratchpad,
  createScratchpadComponent,
  placeScratchpadComponent,
  connectScratchpadPin,
  compileScratchpadToKernelPayload,
} from '../apps/electrophysics-3d/src/bays/cad/freeformScratchpadModel.mjs';
import {
  SUBCIRCUIT_PROVENANCE,
  createSubcircuitMacro,
  createMacroLibrary,
  registerSubcircuitMacro,
  instantiateSubcircuitMacro,
  flattenScratchpadHierarchy,
  evaluateFlatLogicGraph,
  exportFlattenedLogicVerilog,
  exportSubcircuitToLanguage,
} from '../apps/electrophysics-3d/src/bays/cad/subcircuitMacroModel.mjs';
import {
  snapshotFromState,
  buildEplabProject,
  validateEplabProject,
} from '../apps/electrophysics-3d/src/state/project.js';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const wasmPath = path.join(root, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');
const LIB_LOCKED_AT = '2026-12-23T00:00:00.000Z';

async function loadWasmDispatcher() {
  const bytes = fs.readFileSync(wasmPath);
  const mod = await WebAssembly.compile(bytes);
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
  return (workspaceId, payload) => {
    const reqJson = JSON.stringify({
      version: 'ep-kernel/live/1',
      requestId: `v3-008-${workspaceId}`,
      workspaceId,
      payload,
    });
    const reqBytes = encoder.encode(reqJson);
    const ptr = exp.ep_wasm_alloc(reqBytes.length);
    try {
      new Uint8Array(exp.memory.buffer, ptr, reqBytes.length).set(reqBytes);
      const outLen = exp.ep_wasm_dispatch(ptr, reqBytes.length);
      const outPtr = exp.ep_wasm_out_ptr();
      const len = Math.min(outLen, exp.ep_wasm_out_len());
      return JSON.parse(decoder.decode(new Uint8Array(exp.memory.buffer, outPtr, len)));
    } finally {
      exp.ep_wasm_free(ptr, reqBytes.length);
    }
  };
}

function buildRippleAdderHierarchy() {
  const haXor = createScratchpadComponent('logic', 'bin_xor', { id: 'xor0', position: [0, 0] });
  const haAnd = createScratchpadComponent('logic', 'bin_and', {
    id: 'and0',
    nodes: ['a', 'b', 'y'],
    params: { radix: 2, vddV: 1.8 },
    position: [0, 0.7],
  });
  const halfAdder = createSubcircuitMacro({
    id: 'half_adder',
    name: 'Half Adder',
    workspace: 'logic',
    components: [haXor, haAnd],
    wires: [],
    ports: [
      {
        name: 'a', domain: 'logic', width: 1, radix: 2, direction: 'in',
        internalCompId: 'xor0', internalPin: 'a',
        bindings: [{ compId: 'xor0', pin: 'a' }, { compId: 'and0', pin: 'a' }],
      },
      {
        name: 'b', domain: 'logic', width: 1, radix: 2, direction: 'in',
        internalCompId: 'xor0', internalPin: 'b',
        bindings: [{ compId: 'xor0', pin: 'b' }, { compId: 'and0', pin: 'b' }],
      },
      { name: 'sum', domain: 'logic', width: 1, radix: 2, direction: 'out', internalCompId: 'xor0', internalPin: 'y' },
      { name: 'carry', domain: 'logic', width: 1, radix: 2, direction: 'out', internalCompId: 'and0', internalPin: 'y' },
    ],
  });

  let lib = registerSubcircuitMacro(createMacroLibrary(), halfAdder);

  let faGraph = createEmptyWorkspaceScratchpad();
  const ha0 = instantiateSubcircuitMacro(halfAdder, { id: 'ha0', position: [0, 0] });
  const ha1 = instantiateSubcircuitMacro(halfAdder, { id: 'ha1', position: [1.05, 0] });
  const or0 = createScratchpadComponent('logic', 'bin_or', {
    id: 'or0',
    nodes: ['a', 'b', 'y'],
    params: { radix: 2, vddV: 1.8 },
    position: [2.1, 0.7],
  });
  faGraph = placeScratchpadComponent(placeScratchpadComponent(placeScratchpadComponent(faGraph, ha0), ha1), or0);
  faGraph = connectScratchpadPin(faGraph, { fromId: 'ha0', fromPin: 'sum', toId: 'ha1', toPin: 'a', workspace: 'logic' });
  faGraph = connectScratchpadPin(faGraph, { fromId: 'ha0', fromPin: 'carry', toId: 'or0', toPin: 'a', workspace: 'logic' });
  faGraph = connectScratchpadPin(faGraph, { fromId: 'ha1', fromPin: 'carry', toId: 'or0', toPin: 'b', workspace: 'logic' });

  const fullAdder = createSubcircuitMacro({
    id: 'full_adder',
    name: 'Full Adder',
    workspace: 'logic',
    components: faGraph.components,
    wires: faGraph.wires,
    ports: [
      { name: 'a', domain: 'logic', width: 1, radix: 2, direction: 'in', internalCompId: 'ha0', internalPin: 'a' },
      { name: 'b', domain: 'logic', width: 1, radix: 2, direction: 'in', internalCompId: 'ha0', internalPin: 'b' },
      { name: 'cin', domain: 'logic', width: 1, radix: 2, direction: 'in', internalCompId: 'ha1', internalPin: 'b' },
      { name: 'sum', domain: 'logic', width: 1, radix: 2, direction: 'out', internalCompId: 'ha1', internalPin: 'sum' },
      { name: 'cout', domain: 'logic', width: 1, radix: 2, direction: 'out', internalCompId: 'or0', internalPin: 'y' },
    ],
  });
  lib = registerSubcircuitMacro(lib, fullAdder);

  let top = createEmptyWorkspaceScratchpad();
  for (let bit = 0; bit < 4; bit += 1) {
    top = placeScratchpadComponent(top, instantiateSubcircuitMacro(fullAdder, { id: `fa_${bit}`, position: [bit * 1.4, 0] }));
  }
  for (let bit = 0; bit < 3; bit += 1) {
    top = connectScratchpadPin(top, {
      fromId: `fa_${bit}`,
      fromPin: 'cout',
      toId: `fa_${bit + 1}`,
      toPin: 'cin',
      busName: `c_${bit + 1}`,
      workspace: 'logic',
    });
  }

  const flat = flattenScratchpadHierarchy(top, lib);
  const outBindings = {
    s0: { compId: 'fa_0__ha1__xor0', pin: 'y' },
    s1: { compId: 'fa_1__ha1__xor0', pin: 'y' },
    s2: { compId: 'fa_2__ha1__xor0', pin: 'y' },
    s3: { compId: 'fa_3__ha1__xor0', pin: 'y' },
    cout: { compId: 'fa_3__or0', pin: 'y' },
  };
  const inBindings = {
    cin: [{ compId: 'fa_0__ha1__xor0', pin: 'b' }, { compId: 'fa_0__ha1__and0', pin: 'b' }],
  };
  for (let bit = 0; bit < 4; bit += 1) {
    inBindings[`a${bit}`] = [{ compId: `fa_${bit}__ha0__xor0`, pin: 'a' }, { compId: `fa_${bit}__ha0__and0`, pin: 'a' }];
    inBindings[`b${bit}`] = [{ compId: `fa_${bit}__ha0__xor0`, pin: 'b' }, { compId: `fa_${bit}__ha0__and0`, pin: 'b' }];
  }
  return { halfAdder, fullAdder, lib, top, flat, inBindings, outBindings };
}

function buildParamDividerHierarchy() {
  const rTop = createScratchpadComponent('silicon', 'resistor', {
    id: 'r_top',
    nodes: ['vdd', 'mid'],
    params: { R: '$R_TOP' },
    position: [0, 0],
  });
  const rBot = createScratchpadComponent('silicon', 'resistor', {
    id: 'r_bot',
    nodes: ['mid', 'gnd'],
    params: { R: '$R_BOT' },
    position: [0, 0.7],
  });
  const dividerMacro = createSubcircuitMacro({
    id: 'param_divider',
    name: 'Parameterized Divider',
    workspace: 'silicon',
    defaultParams: { R_TOP: 1000, R_BOT: 1000 },
    components: [rTop, rBot],
    wires: [],
    ports: [
      { name: 'vdd', domain: 'electrical', width: 1, radix: 2, direction: 'power', internalCompId: 'r_top', internalPin: 'vdd' },
      { name: 'mid', domain: 'electrical', width: 1, radix: 2, direction: 'out', internalCompId: 'r_top', internalPin: 'mid' },
      { name: 'gnd', domain: 'electrical', width: 1, radix: 2, direction: 'power', internalCompId: 'r_bot', internalPin: 'gnd' },
    ],
  });
  const lib = registerSubcircuitMacro(createMacroLibrary(), dividerMacro);

  let si = createEmptyWorkspaceScratchpad();
  si = placeScratchpadComponent(si, createScratchpadComponent('silicon', 'rail', { id: 'vdd_4v', params: { V: 4.0 }, position: [0, 0] }));
  si = placeScratchpadComponent(si, createScratchpadComponent('silicon', 'gnd', { id: 'gnd_0', position: [0, 0.7] }));
  si = placeScratchpadComponent(si, instantiateSubcircuitMacro(dividerMacro, { id: 'div_a', paramOverrides: { R_TOP: 1000, R_BOT: 3000 }, position: [1.05, 0] }));
  si = placeScratchpadComponent(si, instantiateSubcircuitMacro(dividerMacro, { id: 'div_b', paramOverrides: { R_TOP: 3000, R_BOT: 1000 }, position: [2.1, 0] }));
  const flatSi = flattenScratchpadHierarchy(si, lib);
  return { dividerMacro, lib, si, flatSi };
}

test('V3-008: 3-level hierarchy (Half Adder -> Full Adder -> 4-bit Ripple Adder) passes all 512 truth-table vectors', () => {
  const { halfAdder, flat, outBindings } = buildRippleAdderHierarchy();
  assert.equal(halfAdder.provenance, SUBCIRCUIT_PROVENANCE);
  assert.equal(halfAdder.symbol2D.pins.length, 4);
  assert.equal(halfAdder.enclosure3D.pins.length, 4);
  assert.equal(flat.primitiveCount, 20);
  assert.ok(flat.traceMap['fa_2__ha1__xor0'], 'deterministic hierarchical traceMap populated');

  for (let a = 0; a < 16; a += 1) {
    for (let b = 0; b < 16; b += 1) {
      for (let cin = 0; cin < 2; cin += 1) {
        const ext = {
          'fa_0__ha1__xor0.b': cin,
          'fa_0__ha1__and0.b': cin,
        };
        for (let bit = 0; bit < 4; bit += 1) {
          const av = (a >> bit) & 1;
          const bv = (b >> bit) & 1;
          ext[`fa_${bit}__ha0__xor0.a`] = av;
          ext[`fa_${bit}__ha0__and0.a`] = av;
          ext[`fa_${bit}__ha0__xor0.b`] = bv;
          ext[`fa_${bit}__ha0__and0.b`] = bv;
        }
        const res = evaluateFlatLogicGraph(flat, ext, outBindings);
        const got = res.s0 | (res.s1 << 1) | (res.s2 << 2) | (res.s3 << 3) | (res.cout << 4);
        assert.equal(got, a + b + cin, `mismatch for a=${a}, b=${b}, cin=${cin}: got ${got}`);
      }
    }
  }
});

test('V3-008: parameterized macro flattening, 4-language export & SHA-256-sealed .eplab round-trip', async () => {
  const { dividerMacro, si, flatSi } = buildParamDividerHierarchy();
  const rBotA = flatSi.components.find((c) => c.id === 'div_a__r_bot');
  const rBotB = flatSi.components.find((c) => c.id === 'div_b__r_bot');
  assert.equal(rBotA.params.R, 3000);
  assert.equal(rBotB.params.R, 1000);

  assert.match(exportSubcircuitToLanguage(dividerMacro, 'spice'), /\.SUBCKT param_divider/);
  assert.match(exportSubcircuitToLanguage(dividerMacro, 'verilog'), /module param_divider/);
  assert.match(exportSubcircuitToLanguage(dividerMacro, 'qasm'), /gate param_divider/);
  assert.match(exportSubcircuitToLanguage(dividerMacro, 'acausal'), /model param_divider/);

  const snap = snapshotFromState({
    sandboxComponents: si.components,
    scratchpad: { silicon: si, logic: { components: [], wires: [] }, soc: { components: [], wires: [] }, board: { components: [], wires: [] }, quantum: { components: [], wires: [] } },
    probes: [],
    pulseParams: { amplitude: 25, sigmaNs: 7.5, beta: 0 },
    bay1Mode: 'fridge',
    workspace: 'silicon',
    vddSlider: 4.0,
    drivePowerMW: 5,
    npuAttached: true,
    peelDepth: 0,
    sandboxOpen: true,
    activeBay: 1,
  }, si.wires);
  const sealed = await buildEplabProject(snap, { name: 'macro-test.eplab', referenceLibraryLockedAt: LIB_LOCKED_AT });
  const opened = await validateEplabProject(sealed.project, { referenceLibraryLockedAt: LIB_LOCKED_AT });
  const restoredDivA = opened.state.sandboxComponents.find((c) => c.id === 'div_a');
  assert.equal(restoredDivA.macroId, 'param_divider');
  assert.equal(restoredDivA.paramOverrides.R_BOT, 3000);
});

test('V3-008: live WASM rtlCompile & circuitDc execution of flattened hierarchical macros', async (t) => {
  if (!fs.existsSync(wasmPath)) {
    if (process.env.EP_REQUIRE_WASM === '1') {
      assert.fail(`EP_REQUIRE_WASM=1 but missing ${wasmPath}`);
    }
    t.skip('ep_kernel_wasm.wasm not built in plain Node CI (verified in WASM job with EP_REQUIRE_WASM=1)');
    return;
  }
  const dispatchWasm = await loadWasmDispatcher();

  // 1. Live WASM RTL synthesis of flattened 3-level 4-bit ripple adder
  const { flat, inBindings, outBindings } = buildRippleAdderHierarchy();
  const verilog = exportFlattenedLogicVerilog('ripple_adder_4b', flat, inBindings, outBindings);
  const rtlResp = dispatchWasm('logic', {
    kind: 'rtlCompile',
    verilogSource: verilog,
    topModule: 'ripple_adder_4b',
    clockPeriodPs: 1000,
  });
  assert.equal(rtlResp.admitted, true, `WASM rtlCompile failed: ${JSON.stringify(rtlResp)}`);
  assert.equal(rtlResp.data.moduleName, 'ripple_adder_4b');

  // 2. Live WASM DC MNA solve of parameterized dual divider macro with distinct overrides (3.0 V & 1.0 V)
  const { flatSi } = buildParamDividerHierarchy();
  const payload = compileScratchpadToKernelPayload(flatSi, 'silicon', { vddV: 4.0 });
  const dcResp = dispatchWasm('silicon', payload);
  assert.equal(dcResp.admitted, true, `WASM circuitDc failed: ${JSON.stringify(dcResp)}`);
  const voltages = dcResp?.data?.nodes ?? {};
  assert.ok(
    typeof voltages['div_a__mid'] === 'number' && Math.abs(voltages['div_a__mid'] - 3.0) < 1e-5,
    `div_a__mid=${voltages['div_a__mid']} expected 3.0V (dcResp=${JSON.stringify(dcResp)})`
  );
  assert.ok(
    typeof voltages['div_b__mid'] === 'number' && Math.abs(voltages['div_b__mid'] - 1.0) < 1e-5,
    `div_b__mid=${voltages['div_b__mid']} expected 1.0V (dcResp=${JSON.stringify(dcResp)})`
  );
});

test('V3-008: fail-closed cycle detection (direct self-recursion & indirect A->B->C->A) and missing macro refusal', () => {
  const selfRec = {
    id: 'loop_a',
    name: 'Self Loop',
    workspace: 'logic',
    defaultParams: {},
    ports: [{ name: 'a', domain: 'logic', width: 1, radix: 2, direction: 'in', internalCompId: 'u0', internalPin: 'a', bindings: [{ compId: 'u0', pin: 'a' }] }],
    components: [{ id: 'u0', kind: 'macro_loop_a', macroId: 'loop_a', nodes: ['a'], position: [0, 0] }],
    wires: [],
  };
  assert.throws(() => registerSubcircuitMacro({}, selfRec), /SUBCIRCUIT_CYCLE_DETECTED/);

  const mkRef = (id, child) => ({
    id,
    name: id,
    workspace: 'logic',
    defaultParams: {},
    ports: [{ name: 'p', domain: 'logic', width: 1, radix: 2, direction: 'inout', internalCompId: 'u0', internalPin: 'p', bindings: [{ compId: 'u0', pin: 'p' }] }],
    components: [{ id: 'u0', kind: `macro_${child}`, macroId: child, nodes: ['p'], position: [0, 0] }],
    wires: [],
  });
  const cycLib = { m_a: mkRef('m_a', 'm_b'), m_b: mkRef('m_b', 'm_c'), m_c: mkRef('m_c', 'm_a') };
  assert.throws(
    () => flattenScratchpadHierarchy({ components: [{ id: 'top0', kind: 'macro_m_a', macroId: 'm_a', nodes: ['p'], position: [0, 0] }], wires: [] }, cycLib),
    /SUBCIRCUIT_CYCLE_DETECTED/
  );

  assert.throws(
    () => flattenScratchpadHierarchy({ components: [{ id: 'top0', kind: 'macro_ghost', macroId: 'ghost', nodes: ['p'], position: [0, 0] }], wires: [] }, {}),
    /SUBCIRCUIT_NOT_FOUND/
  );
});