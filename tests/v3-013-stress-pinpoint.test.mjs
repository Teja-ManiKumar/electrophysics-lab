import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  extractActiveDesignFromStore,
  buildOneClickStressRequest,
  pinpointFromYieldReport,
} from '../apps/electrophysics-3d/src/bays/cad/stressPinpointModel.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const wasmPath = path.join(root, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');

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
  return (payload, workspaceId = 'silicon') => {
    const reqJson = JSON.stringify({
      version: 'ep-kernel/live/1',
      requestId: 'v3-013-wasm',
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

test('V3-013 WASM: active user MOSFET SOA & trace ampacity stress drops survival, pinpoints 3D component, fix restores, n==0 -> UNKNOWN', async (t) => {
  if (!fs.existsSync(wasmPath)) {
    if (process.env.EP_REQUIRE_WASM === '1') {
      assert.fail(`EP_REQUIRE_WASM=1 but missing ${wasmPath}`);
    }
    t.skip('ep_kernel_wasm.wasm not built in plain Node CI (verified in WASM job with EP_REQUIRE_WASM=1)');
    return;
  }
  const dispatch = await loadWasmDispatcher();

  // Extract active arbitrary design from mock workbench state
  const activeDesign = extractActiveDesignFromStore({
    workspace: 'silicon',
    vddSlider: 2.15,
    sandboxComponents: [
      { id: 'M_USER_Q7', kind: 'nmos', position: [2, 1], nodes: ['net_gate_q7'], params: { vStressV: 2.15, calibrated: true } },
    ],
    board: {
      pcbAssembly: {
        board: {
          segments: [{ id: 'TR_CU_HOT', net: 'VDD_5V', width_mm: 0.2, thickness_um: 35, current_a: 3.8 }],
        },
      },
    },
  });
  assert.equal(activeDesign.devices.length, 1);
  assert.equal(activeDesign.traces.length, 1);

  const stressedReq = buildOneClickStressRequest({
    workspace: 'silicon',
    trials: 160,
    seed: 2026,
    nominalVddV: 1.8,
    supplyRipple: 'pct_5',
    activeDesign,
  });
  const stressedResp = dispatch(stressedReq, 'silicon');
  assert.equal(stressedResp.admitted, true, JSON.stringify(stressedResp));
  const pinBad = pinpointFromYieldReport(stressedResp.data, activeDesign);
  assert.equal(pinBad.status, 'CALIBRATED');
  assert.equal(pinBad.validationTier, 'MODEL_PREDICTED_PRE_HARDWARE');
  assert.ok(pinBad.unmodeledRisks.length >= 2);
  assert.ok(pinBad.buildSuccessPct !== null && pinBad.buildSuccessPct < 10);
  assert.ok(pinBad.allFaults.some((f) => f.componentId === 'M_USER_Q7'));
  assert.ok(pinBad.allFaults.some((f) => f.componentId === 'TR_CU_HOT'));
  const mosFault = pinBad.allFaults.find((f) => f.componentId === 'M_USER_Q7');
  assert.equal(mosFault.cameraFocusTarget.length, 3);

  // Fix user design: reduce voltage to 1.65V & trace current to 0.25A
  const fixedDesign = {
    ...activeDesign,
    devices: [{ ...activeDesign.devices[0], vStressV: 1.65 }],
    traces: [{ ...activeDesign.traces[0], currentA: 0.25, widthMm: 2.0 }],
  };
  const fixedResp = dispatch(
    buildOneClickStressRequest({
      workspace: 'silicon',
      trials: 160,
      seed: 2026,
      nominalVddV: 1.65,
      supplyRipple: 'pct_5',
      maxDelayPs: 500,
      radix: 2,
      minNoiseMarginV: 0.2,
      activeDesign: fixedDesign,
    }),
    'silicon'
  );
  assert.equal(fixedResp.admitted, true);
  const pinFixed = pinpointFromYieldReport(fixedResp.data, fixedDesign);
  assert.ok(pinFixed.buildSuccessPct !== null && pinFixed.buildSuccessPct >= 99.0);
  assert.ok(pinFixed.wilsonLowPct <= pinFixed.buildSuccessPct && pinFixed.buildSuccessPct <= pinFixed.wilsonHighPct);

  // Negative control: n == 0 returns UNKNOWN (INSUFFICIENT_MODEL_DATA)
  const zeroResp = dispatch(
    buildOneClickStressRequest({ workspace: 'silicon', trials: 0, nominalVddV: 1.65 }),
    'silicon'
  );
  assert.equal(zeroResp.admitted, true);
  const pinZero = pinpointFromYieldReport(zeroResp.data);
  assert.equal(pinZero.isUnknown, true);
  assert.equal(pinZero.status, 'UNKNOWN');
  assert.equal(pinZero.buildSuccessPct, null);
  assert.match(pinZero.unknownReason, /INSUFFICIENT_MODEL_DATA/);
});