import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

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
  return (payload) => {
    const reqJson = JSON.stringify({
      version: 'ep-kernel/live/1',
      requestId: 'v3-012-wasm',
      workspaceId: 'logic',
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

test('V3-012: live WASM static-1 hazard, ring oscillator, 4-var QM/Petrick, Moore traffic FSM & rtlCompile round-trip', async (t) => {
  if (!fs.existsSync(wasmPath)) {
    if (process.env.EP_REQUIRE_WASM === '1') {
      assert.fail(`EP_REQUIRE_WASM=1 but missing ${wasmPath}`);
    }
    t.skip('ep_kernel_wasm.wasm not built in plain Node CI (verified in WASM job with EP_REQUIRE_WASM=1)');
    return;
  }
  const dispatch = await loadWasmDispatcher();

  // 1. Textbook static-1 hazard Y = A!B + BC
  const haz = dispatch({
    kind: 'logicHazardSynth',
    hazardSim: {
      gates: [
        { id: 'u_inv', kind: 'not', inputs: ['B'], output: 'nb', tPlhPs: 20, tPhlPs: 20, delayModel: 'inertial' },
        { id: 'u_and1', kind: 'and', inputs: ['A', 'nb'], output: 'p1', tPlhPs: 10, tPhlPs: 10, delayModel: 'inertial' },
        { id: 'u_and2', kind: 'and', inputs: ['B', 'C'], output: 'p2', tPlhPs: 10, tPhlPs: 10, delayModel: 'inertial' },
        { id: 'u_or', kind: 'or', inputs: ['p1', 'p2'], output: 'Y', tPlhPs: 10, tPhlPs: 10, delayModel: 'inertial' },
      ],
      initialInputs: { A: 1, B: 1, C: 1 },
      transitions: [{ timePs: 100, node: 'B', value: 0 }],
      observeNodes: ['Y'],
      clockPeriodPs: 1000,
    },
  });
  assert.equal(haz.admitted, true, JSON.stringify(haz));
  assert.equal(haz.data.oscillationDetected, false);
  assert.equal(haz.data.hazards.length, 1);
  assert.equal(haz.data.hazards[0].kind, 'static1');
  assert.equal(haz.data.hazards[0].widthPs, 20);

  // 2. Ring oscillator -> deterministic OSCILLATION_DETECTED
  const osc = dispatch({
    kind: 'logicHazardSynth',
    hazardSim: {
      gates: [
        { id: 'i0', kind: 'not', inputs: ['n2'], output: 'n0', tPlhPs: 15, tPhlPs: 15 },
        { id: 'i1', kind: 'not', inputs: ['n0'], output: 'n1', tPlhPs: 15, tPhlPs: 15 },
        { id: 'i2', kind: 'not', inputs: ['n1'], output: 'n2', tPlhPs: 15, tPhlPs: 15 },
      ],
      initialInputs: {},
      transitions: [],
      observeNodes: ['n0'],
    },
  });
  assert.equal(osc.admitted, true);
  assert.equal(osc.data.oscillationDetected, true);
  assert.equal(osc.data.diagnosticCode, 'OSCILLATION_DETECTED');

  // 3. Exact 4-var Karnaugh Quine-McCluskey + Petrick minimization
  const qm = dispatch({
    kind: 'logicHazardSynth',
    qmMinimize: {
      variables: ['A', 'B', 'C', 'D'],
      minterms: [0, 1, 2, 5, 6, 7, 8, 9, 10, 14],
      dontCares: [],
      radix: 2,
      moduleName: 'kmap4_wasm',
      outputName: 'y',
    },
  });
  assert.equal(qm.admitted, true);
  assert.equal(qm.data.verifiedTruthTable, true);
  assert.equal(qm.data.selectedImplicants.length, 3);
  assert.equal(qm.data.literalCount, 7);

  // 4. Moore traffic-controller FSM -> synthesizable Verilog-2005 -> live rtlCompile verification
  const fsm = dispatch({
    kind: 'logicHazardSynth',
    fsmSynth: {
      moduleName: 'traffic_controller',
      machineKind: 'moore',
      inputs: ['timer'],
      outputs: ['green', 'yellow', 'red'],
      initialState: 'GREEN',
      states: [
        { name: 'GREEN', outputs: { green: 1, yellow: 0, red: 0 } },
        { name: 'YELLOW', outputs: { green: 0, yellow: 1, red: 0 } },
        { name: 'RED', outputs: { green: 0, yellow: 0, red: 1 } },
      ],
      transitions: [
        { from: 'GREEN', to: 'GREEN', inputPattern: '0' },
        { from: 'GREEN', to: 'YELLOW', inputPattern: '1' },
        { from: 'YELLOW', to: 'YELLOW', inputPattern: '0' },
        { from: 'YELLOW', to: 'RED', inputPattern: '1' },
        { from: 'RED', to: 'RED', inputPattern: '0' },
        { from: 'RED', to: 'GREEN', inputPattern: '1' },
      ],
      testInputSequence: [0, 1, 0, 1, 1],
    },
  });
  assert.equal(fsm.admitted, true, JSON.stringify(fsm));
  assert.equal(fsm.data.trace[4].nextState, 'GREEN');

  const rtl = dispatch({
    kind: 'rtlCompile',
    verilogSource: fsm.data.verilogRtl,
    topModule: 'traffic_controller',
    clockPeriodPs: 1000,
  });
  assert.equal(rtl.admitted, true, `Synthesized FSM Verilog failed rtlCompile: ${JSON.stringify(rtl)}`);

  // 5. Fail-closed negative control: conflicting FSM transitions refused
  const badFsm = dispatch({
    kind: 'logicHazardSynth',
    fsmSynth: {
      moduleName: 'bad_fsm',
      machineKind: 'moore',
      inputs: ['timer'],
      outputs: ['green'],
      initialState: 'GREEN',
      states: [
        { name: 'GREEN', outputs: { green: 1 } },
        { name: 'RED', outputs: { green: 0 } },
      ],
      transitions: [
        { from: 'GREEN', to: 'GREEN', inputPattern: '1' },
        { from: 'GREEN', to: 'RED', inputPattern: '1' },
      ],
    },
  });
  assert.equal(badFsm.admitted, false);
  assert.match(badFsm.reason, /CONFLICTING_FSM_TRANSITION/);
});