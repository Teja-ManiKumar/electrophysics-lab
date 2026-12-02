import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { createNetlist, solveDC } from '../packages/physics-engine/src/index.mjs';
import { compareArchitectures } from '../packages/chip-engine/src/accelerators.mjs';

const root = new URL('../', import.meta.url);
const wasmPath = new URL('apps/electrophysics-3d/public/wasm/ep_kernel_wasm.wasm', root);

function loadWasmKernel() {
  const bytes = readFileSync(wasmPath);
  const mod = new WebAssembly.Module(bytes);
  const decoder = new TextDecoder();
  const encoder = new TextEncoder();
  let mem = null;
  const imports = {};
  for (const imp of WebAssembly.Module.imports(mod)) {
    if (!imports[imp.module]) imports[imp.module] = {};
    if (imp.kind !== 'function') continue;
    if (imp.name.includes('wbindgen_throw')) {
      imports[imp.module][imp.name] = (ptr, len) => {
        const msg = mem ? decoder.decode(new Uint8Array(mem.buffer, ptr, len)) : 'wasm panic';
        throw new Error(msg);
      };
    } else {
      imports[imp.module][imp.name] = () => 0;
    }
  }
  const inst = new WebAssembly.Instance(mod, imports);
  const exp = inst.exports;
  mem = exp.memory;
  return (reqObj) => {
    const reqBytes = encoder.encode(JSON.stringify(reqObj));
    const ptr = exp.ep_wasm_alloc(reqBytes.length);
    try {
      new Uint8Array(exp.memory.buffer, ptr, reqBytes.length).set(reqBytes);
      const outLen = exp.ep_wasm_dispatch(ptr, reqBytes.length);
      const outPtr = exp.ep_wasm_out_ptr();
      const actualLen = exp.ep_wasm_out_len();
      const json = decoder.decode(new Uint8Array(exp.memory.buffer, outPtr, Math.min(outLen, actualLen)));
      return JSON.parse(json);
    } finally {
      exp.ep_wasm_free(ptr, reqBytes.length);
    }
  };
}

test('WP-8.1 WASM kernel contract: source files declare unified ep-kernel/live/1 protocol', () => {
  const liveRs = readFileSync(new URL('crates/ep-kernel/src/live.rs', root), 'utf8');
  const contractsTs = readFileSync(new URL('apps/electrophysics-3d/src/desktop/contracts.ts', root), 'utf8');
  const ipcRs = readFileSync(new URL('apps/electrophysics-3d/src-tauri/src/ipc.rs', root), 'utf8');
  assert.ok(liveRs.includes('"ep-kernel/live/1"'));
  assert.ok(contractsTs.includes("'ep-kernel/live/1'"));
  assert.ok(ipcRs.includes('kernel_attached: true'));
  assert.match(ipcRs, /pub (?:async )?fn kernel_dispatch\(/);
});

test('WP-8.1 WASM kernel parity against ESM physics/chip/quantum oracles & fail-closed admission', (t) => {
  if (!existsSync(wasmPath)) {
    if (process.env.EP_REQUIRE_WASM === '1') {
      assert.fail('EP_REQUIRE_WASM=1 set, but ep_kernel_wasm.wasm is missing. Run scripts/build-kernel-wasm.mjs.');
    }
    t.skip('ep_kernel_wasm.wasm not built in this Node-only environment (built & verified in wasm/desktop pipelines)');
    return;
  }

  const dispatch = loadWasmKernel();

  // 1. Circuit DC parity against ESM packages/physics-engine/src/mna.mjs
  const nl = createNetlist(['gnd', 'vdd', 'mid']);
  nl.addVSource({ a: 'vdd', b: 'gnd', V: 1.8, label: 'V1' });
  nl.addResistor({ a: 'vdd', b: 'mid', R: 1000, label: 'R1' });
  nl.addResistor({ a: 'mid', b: 'gnd', R: 2000, label: 'R2' });
  const esmCircuit = solveDC(nl);
  const esmMid =
    esmCircuit.nodes instanceof Map
      ? esmCircuit.nodes.get('mid')
      : esmCircuit.nodes?.mid ?? esmCircuit.v?.mid ?? esmCircuit.V?.mid ?? esmCircuit.nodeVoltages?.[2];
  assert.ok(Number.isFinite(esmMid) && Math.abs(esmMid - 1.2) < 1e-9, `unexpected ESM mid: ${esmMid}`);

  const wasmCircuit = dispatch({
    version: 'ep-kernel/live/1',
    requestId: 'parity-circuit',
    workspaceId: 'silicon',
    payload: {
      kind: 'circuitDc',
      nodes: ['gnd', 'vdd', 'mid'],
      elements: [
        { kind: 'vSource', a: 'vdd', b: 'gnd', v: 1.8, label: 'V1' },
        { kind: 'resistor', a: 'vdd', b: 'mid', r: 1000, label: 'R1' },
        { kind: 'resistor', a: 'mid', b: 'gnd', r: 2000, label: 'R2' },
      ],
    },
  });
  assert.equal(wasmCircuit.admitted, true);
  assert.equal(wasmCircuit.backend, 'wasm');
  assert.equal(wasmCircuit.referenceVerified, true);
  assert.ok(Math.abs(wasmCircuit.data.nodes.mid - esmMid) < 1e-9);
  assert.equal(wasmCircuit.frame.format, 'invention-lab/solver-frame/1');

  // 2. Thermal PDE + cryo stage parity
  const wasmThermal = dispatch({
    version: 'ep-kernel/live/1',
    requestId: 'parity-thermal',
    workspaceId: 'silicon',
    payload: { kind: 'thermalStep', cols: 8, rows: 8, dtS: 0.01, steps: 5, powerW: 0.5, drivePowerW: 0.005 },
  });
  assert.equal(wasmThermal.admitted, true);
  assert.ok(wasmThermal.data.gridMaxC > 26.85);
  assert.equal(wasmThermal.data.quenched, false);

  // 3. Logic truth table + ALU composer
  const wasmLogic = dispatch({
    version: 'ep-kernel/live/1',
    requestId: 'parity-logic',
    workspaceId: 'logic',
    payload: { kind: 'logicAnalyze', radix: 4, gate: 'AND' },
  });
  assert.equal(wasmLogic.admitted, true);
  assert.equal(wasmLogic.data.rowCount, 16);

  const wasmAlu = dispatch({
    version: 'ep-kernel/live/1',
    requestId: 'parity-alu',
    workspaceId: 'logic',
    payload: { kind: 'logicAlu', family: 'binary' },
  });
  assert.equal(wasmAlu.admitted, true);
  assert.equal(wasmAlu.data.icId, 'alu_binary');

  // 4. Chip SoC compare parity against ESM packages/chip-engine/src/accelerators.mjs
  const esmSoc = compareArchitectures({ M: 16, N: 16, K: 16 });
  const esmUni = esmSoc.unified_int8 ?? esmSoc.unifiedInt8;
  const esmDis = esmSoc.discrete_int8 ?? esmSoc.discreteInt8;
  const esmUniCycles = esmUni.total_cycles ?? esmUni.totalCycles ?? esmUni.cycles;
  const esmDisCycles = esmDis.total_cycles ?? esmDis.totalCycles ?? esmDis.cycles;
  assert.ok(Number.isFinite(esmUniCycles) && esmUniCycles > 0);
  assert.ok(Number.isFinite(esmDisCycles) && esmDisCycles > 0);

  const wasmChip = dispatch({
    version: 'ep-kernel/live/1',
    requestId: 'parity-chip',
    workspaceId: 'soc',
    payload: { kind: 'chipStep', m: 16, n: 16, k: 16, tileTempsC: [75, 80] },
  });
  assert.equal(wasmChip.admitted, true);
  assert.equal(wasmChip.data.soc.unifiedInt8Cycles, esmUniCycles);
  assert.equal(wasmChip.data.soc.discreteInt8Cycles, esmDisCycles);

  // 5. Quantum QASM, QEC & MPS
  const wasmQasm = dispatch({
    version: 'ep-kernel/live/1',
    requestId: 'parity-qasm',
    workspaceId: 'quantum',
    payload: {
      kind: 'quantumQasm',
      qasm: 'OPENQASM 2.0;\nqreg q[2];\ncreg c[2];\nh q[0];\ncx q[0], q[1];\nmeasure q[0] -> c[0];\nmeasure q[1] -> c[1];',
      seed: 7,
      readoutFidelity: 1.0,
    },
  });
  assert.equal(wasmQasm.admitted, true);
  assert.equal(wasmQasm.data.measurements, 2);

  const wasmQec = dispatch({
    version: 'ep-kernel/live/1',
    requestId: 'parity-qec',
    workspaceId: 'quantum',
    payload: { kind: 'quantumQec', code: 'bitflip', p: 0.05, trials: 64, seed: 11 },
  });
  assert.equal(wasmQec.admitted, true);
  assert.ok(wasmQec.data.logicalErrorRate < 0.15);

  const wasmMps = dispatch({
    version: 'ep-kernel/live/1',
    requestId: 'parity-mps',
    workspaceId: 'quantum',
    payload: { kind: 'quantumMps', nQubits: 12, chiMax: 8 },
  });
  assert.equal(wasmMps.admitted, true);
  assert.equal(wasmMps.data.nQubits, 12);

  // 6. Fail-closed over-budget & protocol drift refusals
  const overQ = dispatch({
    version: 'ep-kernel/live/1',
    requestId: 'parity-over-q',
    workspaceId: 'quantum',
    payload: { kind: 'admissionCheck', request: { kind: 'quantum_interactive', nQubits: 8 } },
  });
  assert.equal(overQ.admitted, false);
  assert.match(overQ.reason, /8 qubits > 6/);

  const badVer = dispatch({
    version: 'ep-kernel/live/999',
    requestId: 'parity-bad-ver',
    workspaceId: 'silicon',
    payload: { kind: 'idle' },
  });
  assert.equal(badVer.admitted, false);
  assert.match(badVer.reason, /protocol version mismatch/);
});
