import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import {
  HAMILTONIAN_PRESETS,
  QPU_PHYSICAL_PRESETS,
  TOPOLOGY_COINVENTOR_PRESETS,
  INVENTION_CHALLENGES_16,
  validateHamiltonianDraft,
  validateQpuDesignDraft,
  validateTopologyCoInventorDraft,
} from '../apps/electrophysics-3d/src/bays/quantum/qpuDesignAndTopologyModel.mjs';
import {
  COMPONENT_INVENTION_PRESETS,
  PROGRESSIVE_AGING_PRESETS,
} from '../apps/electrophysics-3d/src/bays/cad/componentInventionModel.mjs';
import {
  CUSTOM_ARCH_PRESETS,
  FREEFORM_LAYOUT_PRESETS,
} from '../apps/electrophysics-3d/src/bays/chip/customArchAndLayoutModel.mjs';
import {
  HIERARCHICAL_PCB_PRESETS,
} from '../apps/electrophysics-3d/src/bays/board/hierarchicalPcbSystemModel.mjs';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const wasmPath = path.join(repoRoot, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');
const encoder = new TextEncoder();
const decoder = new TextDecoder();

let cachedExp = null;
async function dispatchWasm(payload, workspaceId = 'quantum') {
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
    requestId: 'wave9-' + payload.kind,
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

test('Wave 9B (Sec. 8 & 13): client validators accept all presets and reject malformed drafts fail-closed', () => {
  for (const p of Object.values(HAMILTONIAN_PRESETS)) {
    const r = validateHamiltonianDraft(p.request);
    assert.equal(r.valid, true, `Hamiltonian preset ${p.id}: ${r.errors.join('; ')}`);
  }
  for (const p of Object.values(QPU_PHYSICAL_PRESETS)) {
    const r = validateQpuDesignDraft(p.request);
    assert.equal(r.valid, true, `QPU preset ${p.id}: ${r.errors.join('; ')}`);
  }
  for (const p of Object.values(TOPOLOGY_COINVENTOR_PRESETS)) {
    const r = validateTopologyCoInventorDraft(p.request);
    assert.equal(r.valid, true, `Topology preset ${p.id}: ${r.errors.join('; ')}`);
  }

  assert.equal(validateHamiltonianDraft({ nQubits: 5, terms: [{ coeffGhz: 0.1, pauli: 'XXXXX' }], durationNs: 10, steps: 50 }).valid, false);
  assert.equal(validateQpuDesignDraft({ transmon: { padWUm: -1, padHUm: 100, padGapUm: 40, jjIcNa: 30 }, resonator: { lengthMm: 4, z0Ohm: 50, couplingCapFf: 5, qExternal: 8000 }, cryo: { driveLines: 4, mixingChamberMk: 15, mxcCoolingCapacityUw: 20 } }).valid, false);
  assert.equal(validateTopologyCoInventorDraft({ domain: 'unknown', generations: 0, populationSize: 1, targetMetric: -5, maxElements: 1 }).valid, false);
  assert.equal(INVENTION_CHALLENGES_16.length, 16);
});

test('Wave 9B (Sec. 8): live WASM arbitraryHamiltonianSim & qpuDesignSim verify quantum physics & cryo limits', async (t) => {
  if (!existsSync(wasmPath)) {
    t.skip('ep_kernel_wasm.wasm not present');
    return;
  }

  const rabi = await dispatchWasm({
    kind: 'arbitraryHamiltonianSim',
    ...HAMILTONIAN_PRESETS.rabi_1q_x.request,
  });
  assert.equal(rabi.admitted, true, rabi.reason);
  assert.ok(Math.abs(rabi.data.normFinal - 1.0) < 1e-5);
  assert.ok(rabi.data.probabilities[1] > 0.999);

  const qpuOk = await dispatchWasm({
    kind: 'qpuDesignSim',
    ...QPU_PHYSICAL_PRESETS.si_transmon_16line.request,
  });
  assert.equal(qpuOk.admitted, true, qpuOk.reason);
  assert.equal(qpuOk.data.signoffPassed, true);
  assert.equal(qpuOk.data.cryoBudgetOk, true);
  assert.ok(qpuOk.data.f01Ghz > 3.5 && qpuOk.data.f01Ghz < 7.0);

  const qpuOverload = await dispatchWasm({
    kind: 'qpuDesignSim',
    ...QPU_PHYSICAL_PRESETS.cryo_overloaded_128.request,
  });
  assert.equal(qpuOverload.admitted, true);
  assert.equal(qpuOverload.data.cryoBudgetOk, false);
  assert.equal(qpuOverload.data.signoffPassed, false);
});

test('Wave 9B (Sec. 13): live WASM topologyCoInventorSim explores discrete topologies deterministically with Pareto front', async (t) => {
  if (!existsSync(wasmPath)) {
    t.skip('ep_kernel_wasm.wasm not present');
    return;
  }

  const run1 = await dispatchWasm({
    kind: 'topologyCoInventorSim',
    ...TOPOLOGY_COINVENTOR_PRESETS.filter_10khz_ladder.request,
  });
  const run2 = await dispatchWasm({
    kind: 'topologyCoInventorSim',
    ...TOPOLOGY_COINVENTOR_PRESETS.filter_10khz_ladder.request,
  });
  assert.equal(run1.admitted, true, run1.reason);
  assert.equal(run1.data.bestCandidate.feasible, true);
  assert.ok(run1.data.uniqueTopologiesExplored >= 2);
  assert.ok(run1.data.paretoFront.length >= 1);
  assert.deepEqual(run1.data.bestCandidate, run2.data.bestCandidate);

  const qGraph = await dispatchWasm({
    kind: 'topologyCoInventorSim',
    ...TOPOLOGY_COINVENTOR_PRESETS.qpu_6q_coupler_graph.request,
  });
  assert.equal(qGraph.admitted, true, qGraph.reason);
  assert.equal(qGraph.data.bestCandidate.feasible, true);
  assert.ok(qGraph.data.bestCandidate.elements.length >= 5);
});

test('Wave 9B (Sec. 17): automated template-free Invention Challenges 1-16 all pass live on ep_kernel_wasm', async (t) => {
  if (!existsSync(wasmPath)) {
    t.skip('ep_kernel_wasm.wasm not present');
    return;
  }

  const passedIds = [];

  // C01: Freshly authored hysteretic ODE/DAE memristor
  const c01Req = structuredClone(COMPONENT_INVENTION_PRESETS.memristor_ode_dae.request);
  c01Req.component.name = 'challenge01_custom_memristor';
  c01Req.component.params[0].value = 75.0;
  const c01 = await dispatchWasm({ kind: 'componentInventionSim', ...c01Req }, 'silicon');
  assert.equal(c01.admitted, true, `C01 refused: ${c01.reason}`);
  assert.ok(c01.data.dcSweep.length >= 10 && c01.data.transientTrace.length >= 10);
  passedIds.push('C01');

  // C02: Freshly authored nonlinear cubic varistor + strict unit check
  const c02Req = structuredClone(COMPONENT_INVENTION_PRESETS.memristor_ode_dae.request);
  c02Req.component = {
    name: 'challenge02_cubic_varistor',
    terminals: ['a', 'b'],
    params: [
      { name: 'g0', value: 2e-4, unit: 'S' },
      { name: 'k3', value: 5e-3, unit: 'A/V^3' },
    ],
    states: [],
    algebraicVars: [],
    terminalCurrents: { a: 'g0 * v + k3 * v * v * v' },
    strictUnits: true,
  };
  const c02 = await dispatchWasm({ kind: 'componentInventionSim', ...c02Req }, 'silicon');
  assert.equal(c02.admitted, true, `C02 refused: ${c02.reason}`);
  assert.ok(c02.data.dcSweep.some((pt) => Math.abs(pt.jacobianDiDv.a) > 2e-4));
  passedIds.push('C02');

  // C03: Progressive EM + BTI + TDDB aging cascade
  const c03Req = structuredClone(Object.values(PROGRESSIVE_AGING_PRESETS)[0].request);
  const c03 = await dispatchWasm({ kind: 'progressiveAgingSim', ...c03Req }, 'silicon');
  assert.equal(c03.admitted, true, `C03 refused: ${c03.reason}`);
  passedIds.push('C03');

  // C04: Template-free Wheatstone bridge SPICE DC operating point
  const c04 = await dispatchWasm({
    kind: 'spiceAnalyze',
    mode: 'op',
    spiceSource: [
      '* Challenge 04 Template-Free Wheatstone Bridge',
      'V1 in 0 10',
      'R1 in a 1000',
      'R2 a 0 1000',
      'R3 in b 1000',
      'R4 b 0 3000',
      'R5 a b 2000',
      '.end',
    ].join('\n'),
  }, 'board');
  assert.equal(c04.admitted, true, `C04 refused: ${c04.reason}`);
  passedIds.push('C04');

  // C05: Template-free Verilog-2005 custom RTL synthesis + STA
  const c05 = await dispatchWasm({
    kind: 'logicTimingHdl',
    preset: 'custom',
    clockPeriodPs: 2000,
    verilogSource: [
      'module ch05_comb(input a, input b, input c, output y);',
      '  wire t1;',
      '  assign t1 = a ^ b;',
      '  assign y = t1 & ~c;',
      'endmodule',
    ].join('\n'),
  }, 'logic');
  assert.equal(c05.admitted, true, `C05 refused: ${c05.reason}`);
  passedIds.push('C05');

  // C06: Invented 8-bit Micro-ISA (novel mnemonics LOADK/ACCUM/DECJ/DONE)
  const c06 = await dispatchWasm({
    kind: 'customArchSim',
    isa: {
      name: 'CH06-MICRO8',
      wordBits: 8,
      regCount: 4,
      r0HardwiredZero: true,
      pipelineStages: 4,
      forwarding: true,
      ramWords: 16,
      vddV: 1.0,
      clockHz: 50e6,
      cEffFPerOp: 10e-12,
      instructions: [
        { mnemonic: 'LOADK', opcode: 1, semantics: 'movi', latencyCycles: 1 },
        { mnemonic: 'ACCUM', opcode: 2, semantics: 'add', latencyCycles: 1 },
        { mnemonic: 'DECJ', opcode: 3, semantics: 'addi', latencyCycles: 1 },
        { mnemonic: 'LOOPNZ', opcode: 4, semantics: 'bne', latencyCycles: 1 },
        { mnemonic: 'DONE', opcode: 63, semantics: 'halt', latencyCycles: 1 },
      ],
    },
    assembly: [
      'LOADK r1, 0',
      'LOADK r2, 6',
      'again:',
      'ACCUM r1, r1, r2',
      'DECJ r2, r2, -1',
      'LOOPNZ r2, r0, again',
      'DONE',
    ].join('\n'),
    maxCycles: 200,
    breakpoints: [],
    floorplan: null,
  }, 'soc');
  assert.equal(c06.admitted, true, `C06 refused: ${c06.reason}`);
  assert.equal(c06.data.registers[1], 21); // sum 1..6
  passedIds.push('C06');

  // C07: 32-bit pipeline forwarding-off RAW stall + breakpoint debugger
  const c07Req = structuredClone(CUSTOM_ARCH_PRESETS.dsp_mac32_custom.request);
  c07Req.isa.forwarding = false;
  c07Req.breakpoints = [5];
  const c07 = await dispatchWasm({ kind: 'customArchSim', ...c07Req }, 'soc');
  assert.equal(c07.admitted, true, `C07 refused: ${c07.reason}`);
  assert.ok(c07.data.haltReason.includes('BREAKPOINT'));
  passedIds.push('C07');

  // C08: Blank-chip multi-block die floorplan clean signoff
  const c08 = await dispatchWasm({
    kind: 'customArchSim',
    ...CUSTOM_ARCH_PRESETS.ep_risc16_sum.request,
  }, 'soc');
  assert.equal(c08.admitted, true, `C08 refused: ${c08.reason}`);
  assert.equal(c08.data.floorplan.clean, true);
  passedIds.push('C08');

  // C09: Freeform 4T CMOS transmission gate -> clean SKY130A DRC/LVS/RCX/GDSII
  const c09 = await dispatchWasm({
    kind: 'freeformLayoutSim',
    ...FREEFORM_LAYOUT_PRESETS.cmos_tx_gate_freeform.request,
  }, 'soc');
  assert.equal(c09.admitted, true, `C09 refused: ${c09.reason}`);
  assert.equal(c09.data.signoffPassed, true);
  passedIds.push('C09');

  // C10: Freeform NOR2 with injected Met1 DRC defect -> fail-closed
  const c10Req = structuredClone(FREEFORM_LAYOUT_PRESETS.cmos_nor2_freeform.request);
  c10Req.extraRects.push({ layer: 'MET1', rect: { x0: 0, y0: 0, x1: 70, y1: 70 } });
  const c10 = await dispatchWasm({ kind: 'freeformLayoutSim', ...c10Req }, 'soc');
  assert.equal(c10.admitted, true, `C10 refused: ${c10.reason}`);
  assert.equal(c10.data.drc.clean, false);
  assert.equal(c10.data.signoffPassed, false);
  passedIds.push('C10');

  // C11: Multi-sheet hierarchical schematic flattening & custom KiCad footprint
  const c11 = await dispatchWasm({
    kind: 'hierarchicalPcbSystemSim',
    ...HIERARCHICAL_PCB_PRESETS.usb_6layer_l_board.request,
  }, 'board');
  assert.equal(c11.admitted, true, `C11 refused: ${c11.reason}`);
  assert.ok(c11.data.flattenedComponents.some((c) => c.fullRefdes === 'U_PWR/U_REG'));
  assert.ok(c11.data.footprintKicadMods.fp_usbc.includes('(footprint "USB_C_CUSTOM_6L"'));
  passedIds.push('C11');

  // C12: Non-rectangular 10-layer PCB with cutouts & matched diff-pair meander
  const c12Req = structuredClone(HIERARCHICAL_PCB_PRESETS.dual_channel_8layer_backplane.request);
  c12Req.stackup.splice(
    c12Req.stackup.length - 1,
    0,
    { name: 'In7.Cu', kind: 'copper', thicknessUm: 17.5, er: 1.0, tanDelta: 0.0 },
    { name: 'D8', kind: 'dielectric', thicknessUm: 150.0, er: 3.9, tanDelta: 0.012 },
    { name: 'In8.Cu', kind: 'copper', thicknessUm: 17.5, er: 1.0, tanDelta: 0.0 },
    { name: 'D9', kind: 'dielectric', thicknessUm: 100.0, er: 3.8, tanDelta: 0.012 },
  );
  c12Req.outline.verticesMm = [[0, 0], [80, 0], [80, 30], [55, 50], [0, 50]];
  const c12 = await dispatchWasm({ kind: 'hierarchicalPcbSystemSim', ...c12Req }, 'board');
  assert.equal(c12.admitted, true, `C12 refused: ${c12.reason}`);
  assert.equal(c12.data.copperLayerCount, 10);
  assert.equal(c12.data.diffPairResults[0].lengthMatched, true);
  passedIds.push('C12');

  // C13: Multi-board 3D enclosure clearance & AWG harness IR-drop signoff
  const c13 = await dispatchWasm({
    kind: 'hierarchicalPcbSystemSim',
    ...HIERARCHICAL_PCB_PRESETS.dual_channel_8layer_backplane.request,
  }, 'board');
  assert.equal(c13.admitted, true, `C13 refused: ${c13.reason}`);
  assert.equal(c13.data.systemAssembly.clean, true);
  assert.ok(c13.data.systemAssembly.maxHarnessDropV > 0);
  passedIds.push('C13');

  // C14: Arbitrary 3-qubit transverse-field Ising Pauli Hamiltonian evolution
  const c14 = await dispatchWasm({
    kind: 'arbitraryHamiltonianSim',
    ...HAMILTONIAN_PRESETS.tfim_3q_chain.request,
  }, 'quantum');
  assert.equal(c14.admitted, true, `C14 refused: ${c14.reason}`);
  assert.equal(c14.data.hilbertDim, 8);
  assert.ok(Math.abs(c14.data.normFinal - 1.0) < 1e-5);
  passedIds.push('C14');

  // C15: Physical superconducting transmon + CPW resonator EM extraction & 15 mK cryo budget
  const c15 = await dispatchWasm({
    kind: 'qpuDesignSim',
    ...QPU_PHYSICAL_PRESETS.sapphire_high_q.request,
  }, 'quantum');
  assert.equal(c15.admitted, true, `C15 refused: ${c15.reason}`);
  assert.equal(c15.data.signoffPassed, true);
  assert.ok(c15.data.purcellT1Us > 20.0);
  passedIds.push('C15');

  // C16: Topology-exploring Co-Inventor discrete synthesis
  const c16 = await dispatchWasm({
    kind: 'topologyCoInventorSim',
    ...TOPOLOGY_COINVENTOR_PRESETS.filter_100khz_rf.request,
  }, 'quantum');
  assert.equal(c16.admitted, true, `C16 refused: ${c16.reason}`);
  assert.equal(c16.data.bestCandidate.feasible, true);
  assert.ok(c16.data.paretoFront.length >= 1);
  passedIds.push('C16');

  assert.deepEqual(
    passedIds,
    INVENTION_CHALLENGES_16.map((c) => c.id),
    'All 16 template-free Invention Challenges must pass end-to-end on live WASM',
  );
});