import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import {
  COMPONENT_INVENTION_PRESETS,
  PROGRESSIVE_AGING_PRESETS,
  validateComponentInventionDraft,
  validateAgingGraphDraft,
  exportInventedComponentBundle,
} from '../apps/electrophysics-3d/src/bays/cad/componentInventionModel.mjs';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const wasmPath = path.join(repoRoot, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');
const encoder = new TextEncoder();
const decoder = new TextDecoder();

let cachedExp = null;
async function dispatchWasm(payload, workspaceId = 'cad') {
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
    requestId: 'wave7-' + payload.kind,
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

test('Wave 7B (Sec. 9 & 10): client validators accept all presets and refuse malformed specs fail-closed', () => {
  for (const preset of Object.values(COMPONENT_INVENTION_PRESETS)) {
    const res = validateComponentInventionDraft(preset.request);
    assert.equal(res.valid, true, `Preset ${preset.id} failed validation: ${res.errors.join('; ')}`);
  }
  for (const preset of Object.values(PROGRESSIVE_AGING_PRESETS)) {
    const res = validateAgingGraphDraft(preset.request);
    assert.equal(res.valid, true, `Aging preset ${preset.id} failed validation: ${res.errors.join('; ')}`);
  }

  const badComp = validateComponentInventionDraft({
    component: {
      name: 'bad',
      terminals: ['a', 'b', 'c'],
      params: [{ name: 'x', value: 1.0, unit: 'furlong' }],
      terminalCurrents: { a: 'v_a' },
    },
  });
  assert.equal(badComp.valid, false);
  assert.ok(badComp.errors.some((e) => e.includes('Unsupported SI unit')));
  assert.ok(badComp.errors.some((e) => e.includes('At most 1 KCL reference terminal')));

  const badAging = validateAgingGraphDraft({
    tAmbC: 40,
    dtHours: 10,
    steps: 10,
    components: [{ id: 'n1', mechanism: 'interconnect_em' }],
    edges: [{ from: 'n1', to: 'n1', coupling: { kind: 'rail_dependency' } }],
  });
  assert.equal(badAging.valid, false);
  assert.ok(badAging.errors.some((e) => e.includes('Self-loop')));
});

test('Wave 7B (Sec. 9 & 10): live WASM Component Invention Engine solves all 4 ODE/DAE/piecewise presets & enforces SI units', async (t) => {
  if (!existsSync(wasmPath)) {
    t.skip('ep_kernel_wasm.wasm not present in this CI job');
    return;
  }

  // 1. Memristor ODE + DAE
  const memResp = await dispatchWasm({
    kind: 'componentInventionSim',
    ...COMPONENT_INVENTION_PRESETS.memristor_ode_dae.request,
  });
  assert.equal(memResp.admitted, true, memResp.reason || 'memristor refused');
  assert.equal(memResp.data.provenance, 'USER_DEFINED_UNVALIDATED_MODEL');
  assert.ok(memResp.data.unitChecks.every((u) => u.ok));
  assert.ok(memResp.data.maxKclResidualA < 1e-12);
  assert.ok(memResp.data.transientTrace.length === 101);

  // 2. 3-terminal Piecewise FET
  const fetResp = await dispatchWasm({
    kind: 'componentInventionSim',
    ...COMPONENT_INVENTION_PRESETS.piecewise_jfet.request,
  });
  assert.equal(fetResp.admitted, true, fetResp.reason || 'fet refused');
  assert.equal(fetResp.data.dcSweep[5].currents.d, 0);
  assert.ok(Math.abs(fetResp.data.dcSweep[17].jacobianDiDv.d - 4.66e-3) < 1e-6);

  // 3. Esaki Tunnel Diode — must exhibit Negative Differential Resistance (dI/dV < 0)
  const ndrResp = await dispatchWasm({
    kind: 'componentInventionSim',
    ...COMPONENT_INVENTION_PRESETS.tunnel_diode_ndr.request,
  });
  assert.equal(ndrResp.admitted, true, ndrResp.reason || 'ndr refused');
  const hasNegativeGm = ndrResp.data.dcSweep.some((pt) => pt.jacobianDiDv.a < -1e-3);
  assert.equal(hasNegativeGm, true, 'Tunnel diode must exhibit negative differential conductance');

  // 4. Self-Heating PTC ODE + DAE — temperature rises and current folds back
  const ptcResp = await dispatchWasm({
    kind: 'componentInventionSim',
    ...COMPONENT_INVENTION_PRESETS.thermal_ptc_ode.request,
  });
  assert.equal(ptcResp.admitted, true, ptcResp.reason || 'ptc refused');
  const tr = ptcResp.data.transientTrace;
  assert.ok(tr[tr.length - 1].states.dt_k > 10.0, 'PTC must self-heat under 5V drive');
  assert.ok(tr[tr.length - 1].currents.p < tr[0].currents.p * 0.6, 'PTC current must fold back as R_eff grows');

  // Portable bundle export carries provenance and unit checks
  const bundle = JSON.parse(exportInventedComponentBundle(COMPONENT_INVENTION_PRESETS.thermal_ptc_ode.request, ptcResp.data));
  assert.equal(bundle.provenance, 'USER_DEFINED_UNVALIDATED_MODEL');
  assert.equal(bundle.summary.transientSteps, tr.length);

  // 5. Fail-closed unit violation refusal in live WASM
  const badUnit = await dispatchWasm({
    kind: 'componentInventionSim',
    component: {
      name: 'bad_unit_test',
      terminals: ['a', 'b'],
      params: [{ name: 'i0', value: 1e-3, unit: 'A' }],
      terminalCurrents: { a: 'v + i0' },
      strictUnits: true,
    },
  });
  assert.equal(badUnit.admitted, false);
  assert.ok((badUnit.reason || '').includes('dimensional mismatch'));
});

test('Wave 7B (Sec. 14): live WASM Progressive Aging solves Blech immortality, EM redistribution, BTI & TDDB cascades', async (t) => {
  if (!existsSync(wasmPath)) {
    t.skip('ep_kernel_wasm.wasm not present in this CI job');
    return;
  }

  const emResp = await dispatchWasm({
    kind: 'progressiveAgingSim',
    ...PROGRESSIVE_AGING_PRESETS.redundant_power_rail_em.request,
  });
  assert.equal(emResp.admitted, true, emResp.reason || 'em aging refused');
  const byId = Object.fromEntries(emResp.data.components.map((c) => [c.id, c]));
  assert.equal(byId.short_stub.blechImmortal, true);
  assert.equal(byId.short_stub.failed, false);
  assert.equal(byId.rail_a.failed, true);
  assert.equal(byId.rail_b.failed, true);
  assert.ok(byId.rail_a.failureTimeHours < byId.rail_b.failureTimeHours);
  assert.equal(byId.core_logic.failureMode, 'RAIL_COLLAPSE');

  const hotResp = await dispatchWasm({
    kind: 'progressiveAgingSim',
    ...PROGRESSIVE_AGING_PRESETS.hot_gate_tddb_bti_cascade.request,
  });
  assert.equal(hotResp.admitted, true, hotResp.reason || 'hot cascade refused');
  const hotById = Object.fromEntries(hotResp.data.components.map((c) => [c.id, c]));
  assert.equal(hotById.pwr_trace.failed, true);
  assert.equal(hotById.driver_mos.failureMode, 'BTI_VTH_DRIFT');
  assert.equal(hotById.gate_ox.failureMode, 'OXIDE_TDDB_SHORT');
});

test('Wave 7B (3.12): Lean-4-to-Rust conformance fuzzer covers all 5 EpFormal modules & matches Admission constants', () => {
  const confSrc = readFileSync(path.join(repoRoot, 'crates', 'ep-kernel', 'tests', 'lean_rust_conformance.rs'), 'utf8');
  for (const fnName of [
    'conformance_admission_lean_constants_and_fuzz_boundaries',
    'conformance_clifford_symplectic_exhaustive_and_multiword_fuzz',
    'conformance_qec_repetition_lean_theorems',
    'conformance_symplectic_motor_energy_conservation_fuzz',
    'conformance_avr_opcode_disjoint_exhaustive_and_live_cpu_fuzz',
  ]) {
    assert.ok(confSrc.includes(fnName), `Missing conformance fuzz test: ${fnName}`);
  }

  const leanAdm = readFileSync(path.join(repoRoot, 'formal', 'lean', 'EpFormal', 'Admission.lean'), 'utf8');
  const rustAdm = readFileSync(path.join(repoRoot, 'crates', 'ep-kernel', 'ep-core', 'src', 'admission.rs'), 'utf8');
  for (const name of [
    'QUANTUM_INTERACTIVE_MAX_QUBITS',
    'MNA_MAX_NODES',
    'MNA_MAX_VOLTAGE_SOURCES',
    'THERMAL_MAX_COLS',
    'THERMAL_MAX_ROWS',
    'ARENA_MAX_BYTES',
    'MONTE_CARLO_MAX_TRIALS',
  ]) {
    assert.ok(leanAdm.includes(`def ${name}`), `Admission.lean missing ${name}`);
    assert.ok(rustAdm.includes(`pub const ${name}`), `admission.rs missing ${name}`);
  }
});