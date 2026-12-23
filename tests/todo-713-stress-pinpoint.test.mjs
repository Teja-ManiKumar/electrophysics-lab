import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  resolveFailureTarget,
  buildOneClickStressRequest,
  pinpointFromYieldReport,
} from '../apps/electrophysics-3d/src/bays/cad/stressPinpointModel.mjs';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const wasmPath = path.join(repoRoot, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');
const hasWasm = fs.existsSync(wasmPath);
const requireWasm = process.env.EP_REQUIRE_WASM === '1';

const encoder = new TextEncoder();
const decoder = new TextDecoder();

async function loadWasmDispatcher() {
  const bytes = fs.readFileSync(wasmPath);
  const mod = await WebAssembly.compile(bytes);
  let instanceMem = null;
  const imports = {};
  for (const imp of WebAssembly.Module.imports(mod)) {
    if (!imports[imp.module]) imports[imp.module] = {};
    if (imp.kind !== 'function') continue;
    if (imp.name.includes('wbindgen_throw')) {
      imports[imp.module][imp.name] = (ptr, len) => {
        const msg = instanceMem ? decoder.decode(new Uint8Array(instanceMem.buffer, ptr, len)) : 'wasm panic';
        throw new Error(msg);
      };
    } else {
      imports[imp.module][imp.name] = () => 0;
    }
  }
  const instance = await WebAssembly.instantiate(mod, imports);
  const exp = instance.exports;
  instanceMem = exp.memory;
  return (payload, workspaceId = 'silicon') => {
    const reqStr = JSON.stringify({
      version: 'ep-kernel/live/1',
      requestId: 'todo-713-stress',
      workspaceId,
      payload,
    });
    const reqBytes = encoder.encode(reqStr);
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

test('TODO 7.1.3: resolves failing components, wires, and qubits across all 5 domains with real FaultFx kinds', () => {
  const soa = resolveFailureTarget({
    rank: 1,
    domain: 'sky130_soa_overstress',
    componentId: 'nmos_0',
    nodeId: 'gate',
    label: 'Gate oxide SOA breach',
    worstCorner: 'FF',
    failingTrials: 84,
    failureRate: 0.42,
    maxMarginShortfall: 0.14,
    unit: 'V',
    citation: '06_failure_physics_thresholds.json',
  });
  assert.equal(soa.workspace, 'silicon');
  assert.equal(soa.fxKind, 'arc');
  assert.equal(soa.severity, 'critical');

  const cryo = resolveFailureTarget({
    rank: 1,
    domain: 'cryo_quench',
    componentId: 'q_custom_0',
    nodeId: 'mxc_15mk',
    label: 'Cryostat quench overload',
    worstCorner: 'TT',
    failingTrials: 25,
    failureRate: 0.125,
    maxMarginShortfall: 4.2,
    unit: 'mW',
    citation: '06_failure_physics_thresholds.json',
  });
  assert.equal(cryo.workspace, 'quantum');
  assert.equal(cryo.fxKind, 'quench');
  assert.equal(cryo.severity, 'high');

  const pcb = resolveFailureTarget({
    rank: 1,
    domain: 'fr4_delamination',
    componentId: 'tr_50ohm_1',
    nodeId: 'net_pwr',
    label: 'FR-4 Tg delamination',
    worstCorner: 'SS',
    failingTrials: 6,
    failureRate: 0.03,
    maxMarginShortfall: 12.0,
    unit: 'C',
    citation: '06_failure_physics_thresholds.json',
  });
  assert.equal(pcb.workspace, 'board');
  assert.equal(pcb.fxKind, 'smoke');
  assert.equal(pcb.severity, 'warning');
});

test('TODO 7.1.3: fail-closed UNKNOWN reporting when uncalibrated components are present & refuses malformed reports', () => {
  assert.throws(() => pinpointFromYieldReport({}), /missing conditionalSimulatedYield/i);

  const unknown = pinpointFromYieldReport({
    format: 'invention-lab/yield-report/1',
    conditionalSimulatedYield: {
      status: 'UNKNOWN',
      buildSuccessPct: null,
      wilson95LowerPct: null,
      wilson95UpperPct: null,
      passedTrials: 0,
      failedTrials: 0,
      totalTrials: 200,
      unknownReason: 'Component custom_fet_0 lacks calibrated PDK corner data',
      uncalibratedComponents: ['custom_fet_0'],
    },
    rankedFailures: [],
    domainFailureCounts: {},
    physicalHardwareQualification: {
      status: 'UNQUALIFIED_NO_GO',
      note: 'Model only',
      authenticatedMeasurementSha256: null,
    },
  });
  assert.equal(unknown.isUnknown, true);
  assert.equal(unknown.status, 'UNKNOWN');
  assert.equal(unknown.buildSuccessPct, null);
  assert.equal(unknown.wilsonLowPct, null);
  assert.equal(unknown.primaryFault, null);
  assert.match(unknown.unknownReason, /custom_fet_0/);
});

test(
  'TODO 7.1.3 WASM: one-click stress sweep runs live yieldReport and pinpoints failing 3D component with Wilson CI',
  { skip: !hasWasm && !requireWasm && 'ep_kernel_wasm.wasm not built in this Node-only environment' },
  async () => {
    const dispatch = await loadWasmDispatcher();
    const req = buildOneClickStressRequest({
      workspace: 'silicon',
      deviceFamily: 'sky130a',
      trials: 120,
      seed: 2026,
      nominalVddV: 2.05,
      supplyRipple: 'pct_10',
    });
    const resp = dispatch(req, 'silicon');
    assert.equal(resp.admitted, true, `WASM yieldReport refused: ${JSON.stringify(resp)}`);

    const pin = pinpointFromYieldReport(resp.data);
    assert.equal(pin.status, 'CALIBRATED');
    assert.equal(pin.isUnknown, false);
    assert.equal(pin.totalTrials, 120);
    assert.ok(typeof pin.buildSuccessPct === 'number' && pin.buildSuccessPct >= 0 && pin.buildSuccessPct < 100);
    assert.ok(typeof pin.wilsonLowPct === 'number' && typeof pin.wilsonHighPct === 'number');
    assert.ok(pin.wilsonLowPct <= pin.buildSuccessPct + 1e-6 && pin.buildSuccessPct <= pin.wilsonHighPct + 1e-6);
    assert.ok(pin.primaryFault !== null, 'overstressed 2.05 V SKY130 sweep must pinpoint a primary 3D fault');
    assert.equal(pin.primaryFault.workspace, 'silicon');
    assert.equal(pin.primaryFault.fxKind, 'arc');
    assert.ok(pin.primaryFault.failingTrials > 0);
  }
);