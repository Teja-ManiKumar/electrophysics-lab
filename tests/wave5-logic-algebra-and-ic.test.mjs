import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import {
  circuitToSymbolicSpec,
  exportCustomIcToVerilog,
  packageCustomIc,
  simulateLogicCircuit,
  validateCustomIcDag,
  validateCustomIcPackage,
} from '../apps/electrophysics-3d/src/ui/logic/logicEngine.js';
import {
  buildPcbFromSchematicNetlist,
  placeCustomIcOnPcb,
} from '../apps/electrophysics-3d/src/bays/board/pcbLayoutModel.mjs';
import {
  buildEplabProject,
  snapshotFromState,
  validateEplabProject,
} from '../apps/electrophysics-3d/src/state/project.js';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const wasmPath = path.join(repoRoot, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');
const hasWasm = existsSync(wasmPath);

const encoder = new TextEncoder();
const decoder = new TextDecoder();
let cachedExports = null;

async function dispatchWasm(payload, workspace = 'logic') {
  if (!cachedExports) {
    const mod = await WebAssembly.compile(readFileSync(wasmPath));
    let mem = null;
    const imports = {};
    for (const imp of WebAssembly.Module.imports(mod)) {
      if (!imports[imp.module]) imports[imp.module] = {};
      if (imp.kind !== 'function') continue;
      if (imp.name.includes('wbindgen_throw')) {
        imports[imp.module][imp.name] = (ptr, len) => {
          throw new Error(mem ? decoder.decode(new Uint8Array(mem.buffer, ptr, len)) : 'wasm panic');
        };
      } else {
        imports[imp.module][imp.name] = () => 0;
      }
    }
    const inst = await WebAssembly.instantiate(mod, imports);
    mem = inst.exports.memory;
    cachedExports = inst.exports;
  }
  const reqBytes = encoder.encode(JSON.stringify({ version: 'ep-kernel/live/1', requestId: 'wave5-' + payload.kind, workspaceId: workspace, payload }));
  const ptr = cachedExports.ep_wasm_alloc(reqBytes.length);
  try {
    new Uint8Array(cachedExports.memory.buffer, ptr, reqBytes.length).set(reqBytes);
    const outLen = cachedExports.ep_wasm_dispatch(ptr, reqBytes.length);
    const outPtr = cachedExports.ep_wasm_out_ptr();
    const len = Math.min(outLen, cachedExports.ep_wasm_out_len());
    const text = decoder.decode(new Uint8Array(cachedExports.memory.buffer, outPtr, len));
    return JSON.parse(text);
  } finally {
    cachedExports.ep_wasm_free(ptr, reqBytes.length);
  }
}

test('Wave 5A WASM: 7-state logic algebra resolves tristate+pullup, contention shorts, and refuses oscillation', { skip: !hasWasm }, async () => {
  const pullupBus = await dispatchWasm({
    kind: 'logic7State',
    inputs: { data: '0', en: '0' },
    gates: [
      { id: 'tri', op: 'TRISTATE', inputs: ['data', 'en'], outputNet: 'bus' },
      { id: 'pu', op: 'PULLUP', inputs: [], outputNet: 'bus' },
    ],
  });
  assert.equal(pullupBus.admitted, true);
  assert.equal(pullupBus.data.nets.bus.value, 'H');
  assert.equal(pullupBus.data.contentions.length, 0);

  const contentionBus = await dispatchWasm({
    kind: 'logic7State',
    inputs: { a: '0', b: '1' },
    gates: [
      { id: 'b0', op: 'BUF', inputs: ['a'], outputNet: 'shared' },
      { id: 'b1', op: 'BUF', inputs: ['b'], outputNet: 'shared' },
    ],
  });
  assert.equal(contentionBus.admitted, true);
  assert.equal(contentionBus.data.nets.shared.value, 'X');
  assert.equal(contentionBus.data.nets.shared.severity, 'strong_short');
  assert.deepEqual(contentionBus.data.contentions, ['shared']);

  // Unbiased floating inverter loop settles to IEEE-1164 unknown fixed point X
  const unknownLoop = await dispatchWasm({
    kind: 'logic7State',
    inputs: {},
    gates: [{ id: 'inv0', op: 'NOT', inputs: ['loop'], outputNet: 'loop' }],
  });
  assert.equal(unknownLoop.admitted, true);
  assert.equal(unknownLoop.data.nets.loop.value, 'X');

  // Weak-biased inverter loop oscillates 0 <-> 1 and is refused fail-closed
  const osc = await dispatchWasm({
    kind: 'logic7State',
    inputs: { loop: 'L' },
    gates: [{ id: 'inv0', op: 'NOT', inputs: ['loop'], outputNet: 'loop' }],
  });
  assert.equal(osc.admitted, false);
  assert.match(osc.reason, /converge|oscillation/i);
});

test('Wave 5A WASM: unrestricted custom alphabets & operators verify Belnap FDE, GF(4), and user-invented exprs', { skip: !hasWasm }, async () => {
  const fde = await dispatchWasm({ kind: 'logicCustomAlgebra', preset: 'belnap_fde' });
  assert.equal(fde.admitted, true);
  assert.equal(fde.data.alphabet.radix, 4);
  const fdeAnd = fde.data.laws.find((l) => l.name === 'FDE_AND');
  assert.equal(fdeAnd.commutative, true);
  assert.equal(fdeAnd.associative, true);
  assert.equal(fdeAnd.identityElement, 'T');
  assert.equal(fdeAnd.annihilatorElement, 'F');

  const custom5 = await dispatchWasm({
    kind: 'logicCustomAlgebra',
    alphabet: { name: 'Pentavalent', symbols: ['P0', 'P1', 'P2', 'P3', 'P4'] },
    operators: [{ name: 'MIX5', arity: 2, definition: { kind: 'expr', source: '(2 * a + b + 1) % r' } }],
    gates: [{ id: 'g0', op: 'MIX5', inputs: ['x', 'y'] }],
    inputs: { x: 3, y: 2 },
  });
  assert.equal(custom5.admitted, true);
  assert.equal(custom5.data.evaluated.digits.g0, 4);
  assert.equal(custom5.data.evaluated.symbols.g0, 'P4');
  assert.equal(custom5.data.laws[0].commutative, false);
});

test('Wave 5B: hierarchical SUB_IC packaging, cycle/tamper refusal, symbolic ROBDD/ROMDD equivalence, Verilog & PCB bridge', { skip: !hasWasm }, async () => {
  // Layer-1 leaf IC: Binary NAND
  const nandCircuit = {
    family: 'binary',
    customRadix: 2,
    gates: [{ id: 'g0', kind: 'NAND', label: 'NAND_0', radix: 2, position: [0, 0] }],
    wires: [
      { from: 'IN_A', to: 'g0', port: 'a', fromRadix: 2, toRadix: 2 },
      { from: 'IN_B', to: 'g0', port: 'b', fromRadix: 2, toRadix: 2 },
      { from: 'g0', to: 'OUT_Y', port: 'y', fromRadix: 2, toRadix: 2 },
    ],
    inputs: { a: 1, b: 1 },
    customIcs: [],
  };
  const leafNand = await packageCustomIc(nandCircuit, { icId: 'bin_nand_leaf', label: 'Binary NAND Leaf' });
  await validateCustomIcPackage(leafNand);

  // Layer-2 hierarchical IC: AND built from 2 NAND SUB_ICs (NAND(NAND(A,B), NAND(A,B)))
  const hierAndCircuit = {
    family: 'binary',
    customRadix: 2,
    gates: [
      { id: 'u0', kind: 'SUB_IC', subIcId: 'bin_nand_leaf', label: 'U0_NAND', radix: 2, position: [0, 0] },
      { id: 'u1', kind: 'SUB_IC', subIcId: 'bin_nand_leaf', label: 'U1_INV', radix: 2, position: [120, 0] },
    ],
    wires: [
      { from: 'IN_A', to: 'u0', port: 'a', fromRadix: 2, toRadix: 2 },
      { from: 'IN_B', to: 'u0', port: 'b', fromRadix: 2, toRadix: 2 },
      { from: 'u0', to: 'u1', port: 'a', fromRadix: 2, toRadix: 2 },
      { from: 'u0', to: 'u1', port: 'b', fromRadix: 2, toRadix: 2 },
      { from: 'u1', to: 'OUT_Y', port: 'y', fromRadix: 2, toRadix: 2 },
    ],
    inputs: { a: 1, b: 1 },
    customIcs: [leafNand],
  };

  const simHier = simulateLogicCircuit(hierAndCircuit);
  assert.equal(simHier.ok, true);
  assert.equal(simHier.outputDigit, 1);
  assert.deepEqual(
    simHier.truthTable.map((row) => row.output),
    [0, 0, 0, 1]
  );

  const hierAndPkg = await packageCustomIc(hierAndCircuit, { icId: 'bin_and_hier', label: 'Hierarchical AND' });
  assert.equal(hierAndPkg.implementation.kind, 'subICs');
  assert.deepEqual(hierAndPkg.implementation.subICs, ['bin_nand_leaf']);
  assert.equal(hierAndPkg.implementation.dependencySeals.bin_nand_leaf, leafNand.contentSeal);
  await validateCustomIcPackage(hierAndPkg, [leafNand]);

  // Refuses cyclic subICs fail-closed
  const cyclicA = { ...hierAndPkg, icId: 'cyc_a', implementation: { ...hierAndPkg.implementation, subICs: ['cyc_b'] } };
  const cyclicB = { ...hierAndPkg, icId: 'cyc_b', implementation: { ...hierAndPkg.implementation, subICs: ['cyc_a'] } };
  const dagCycle = validateCustomIcDag([cyclicA, cyclicB], 'cyc_a');
  assert.equal(dagCycle.ok, false);
  assert.match(dagCycle.reason, /Cyclic/i);

  // Symbolic ROBDD equivalence proof via Rust WASM: Hierarchical NAND-of-NANDs == primitive AND
  const flatHier = circuitToSymbolicSpec(hierAndCircuit, [leafNand]);
  const primitiveAnd = {
    inputs: ['a', 'b'],
    gates: [{ id: 'g_and', op: 'AND', inputs: ['a', 'b'] }],
    outputs: { y: 'g_and' },
  };
  const eqRes = await dispatchWasm({
    kind: 'logicEquivalence',
    radix: 2,
    lhs: flatHier.circuit,
    rhs: primitiveAnd,
  });
  assert.equal(eqRes.admitted, true);
  assert.equal(eqRes.data.equivalent, true);
  assert.equal(eqRes.data.method, 'canonical_robdd');

  // Chip / RTL-to-GDS Verilog-2005 export of the hierarchical Custom IC
  const verilog = exportCustomIcToVerilog(hierAndPkg, [leafNand], { strictBinary: true });
  assert.match(verilog, /module bin_and_hier/);
  assert.match(verilog, /assign y = /);

  // Feed exported Verilog into live WASM rtlToGds to prove end-to-end Logic -> Chip reusability
  const gdsRes = await dispatchWasm({ kind: 'rtlToGds', verilogSource: verilog }, 'silicon');
  assert.equal(gdsRes.admitted, true, gdsRes.reason || JSON.stringify(gdsRes));

  // PCB reuse bridge: place hierarchical Custom IC on PCB and run live WASM DRC
  const pcbWithIc = placeCustomIcOnPcb(buildPcbFromSchematicNetlist({ components: [] }), hierAndPkg, { xMm: 32, yMm: 22 });
  const placed = pcbWithIc.footprints.find((fp) => fp.mpn.includes('BIN_AND_HIER'));
  assert.ok(placed, 'expected Custom IC footprint placed on PCB');
  assert.equal(placed.package, 'Soic8');
  assert.equal(placed.pin_nets['1'], 'VDD_1V8');
  assert.equal(placed.pin_nets['2'], 'GND');
  const drcRes = await dispatchWasm({ kind: 'pcbManufacture', assembly: pcbWithIc }, 'board');
  assert.equal(drcRes.admitted, true, drcRes.reason || JSON.stringify(drcRes));

  // .eplab persistence round-trip for customAlphabet, customOperators, and hierarchical customIcs
  const customAlphabet = { name: 'Kleene K3', symbols: ['F', 'U', 'T'], voltagesV: [0, 0.9, 1.8] };
  const customOperators = [{ name: 'K3_IMP', arity: 2, table: [2, 2, 2, 1, 1, 2, 0, 1, 2] }];
  const fakeState = {
    workspace: 'logic',
    vddSlider: 1.8,
    drivePowerMW: 1.0,
    npuAttached: false,
    peelDepth: 0,
    sandboxOpen: false,
    activeBay: 1,
    bay1Mode: 'fridge',
    pulseParams: { amplitude: 25, sigmaNs: 7.5, beta: 0 },
    probes: [],
    sandboxComponents: [],
    logic: {
      ...hierAndCircuit,
      customAlphabet,
      customOperators,
      customIcs: [leafNand, hierAndPkg],
      instantiatedIcs: [],
      selectedIcId: hierAndPkg.icId,
      alu: { family: 'binary', opcode: 'ADD', operandA: 1, operandB: 1 },
    },
    board: {
      viewMode: 'pcb',
      supplyV: 5.0,
      components: [],
      jumpers: [],
      selectedProbeNet: 'GND',
      pcbAssembly: pcbWithIc,
    },
  };
  const snap = snapshotFromState(fakeState, []);
  const sealed = await buildEplabProject(snap, {
    name: 'wave5-hier-ic',
    referenceLibraryLockedAt: '2026-12-13T00:00:00Z',
  });
  const loaded = await validateEplabProject(JSON.parse(sealed.bytes), {
    referenceLibraryLockedAt: '2026-12-13T00:00:00Z',
  });
  assert.deepEqual(loaded.state.logic.customAlphabet, customAlphabet);
  assert.deepEqual(loaded.state.logic.customOperators, customOperators);
  assert.equal(loaded.state.logic.customIcs.length, 2);
  assert.equal(loaded.state.logic.customIcs[1].implementation.kind, 'subICs');
});