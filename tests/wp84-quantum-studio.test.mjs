import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

let cachedDispatch = null;

function loadWasmKernel() {
  if (cachedDispatch) return cachedDispatch;
  const wasmPath = path.join(repoRoot, 'apps/electrophysics-3d/public/wasm/ep_kernel_wasm.wasm');
  if (!existsSync(wasmPath)) {
    if (process.env.EP_REQUIRE_WASM === '1') {
      throw new Error('EP_REQUIRE_WASM=1 but WASM binary missing at ' + wasmPath);
    }
    return null;
  }
  const mod = new WebAssembly.Module(readFileSync(wasmPath));
  const dec = new TextDecoder();
  const enc = new TextEncoder();
  let mem = null;
  const imports = {};
  for (const imp of WebAssembly.Module.imports(mod)) {
    imports[imp.module] = imports[imp.module] || {};
    if (imp.kind === 'function') {
      imports[imp.module][imp.name] = imp.name.includes('wbindgen_throw')
        ? (ptr, len) => {
            throw new Error(mem ? dec.decode(new Uint8Array(mem.buffer, ptr, len)) : 'wasm panic');
          }
        : () => 0;
    }
  }
  const inst = new WebAssembly.Instance(mod, imports);
  const exp = inst.exports;
  mem = exp.memory;
  cachedDispatch = function dispatch(payload, requestId = 'wp84-node') {
    const req = enc.encode(
      JSON.stringify({
        version: 'ep-kernel/live/1',
        requestId,
        workspaceId: 'quantum',
        payload,
      }),
    );
    const ptr = exp.ep_wasm_alloc(req.length);
    try {
      new Uint8Array(exp.memory.buffer, ptr, req.length).set(req);
      const outLen = exp.ep_wasm_dispatch(ptr, req.length);
      const outPtr = exp.ep_wasm_out_ptr();
      const outCap = exp.ep_wasm_out_len();
      return JSON.parse(dec.decode(new Uint8Array(exp.memory.buffer, outPtr, Math.min(outLen, outCap))));
    } finally {
      exp.ep_wasm_free(ptr, req.length);
    }
  };
  return cachedDispatch;
}

test('WP-8.4: OpenQASM 2/3 Bell, GHZ-3 & DRAG execute deterministically and refuse dense 7q & malformed QASM', (t) => {
  const dispatch = loadWasmKernel();
  if (!dispatch) return t.skip('WASM kernel not built');

  const bellQasm = [
    'OPENQASM 2.0;',
    'qreg q[2];',
    'creg c[2];',
    'h q[0];',
    'cx q[0], q[1];',
    'measure q[0] -> c[0];',
    'measure q[1] -> c[1];',
  ].join('\n');

  const bell1 = dispatch({ kind: 'quantumQasm', qasm: bellQasm, seed: 7, readoutFidelity: 1.0 }, 'qasm-bell-1');
  const bell2 = dispatch({ kind: 'quantumQasm', qasm: bellQasm, seed: 7, readoutFidelity: 1.0 }, 'qasm-bell-2');
  assert.equal(bell1.admitted, true);
  assert.equal(bell1.provenance.badge, 'SIMULATED_NOISY_QUANTUM');
  assert.equal(bell1.data.nQubits, 2);
  assert.equal(bell1.data.bits[0], bell1.data.bits[1]);
  assert.deepEqual(bell1.data.bits, bell2.data.bits);
  assert.equal(bell1.data.blochVectors.length, 2);

  const ghzQasm = [
    'OPENQASM 2.0;',
    'qreg q[3];',
    'creg c[3];',
    'h q[0];',
    'cx q[0], q[1];',
    'cx q[1], q[2];',
    'measure q[0] -> c[0];',
    'measure q[1] -> c[1];',
    'measure q[2] -> c[2];',
  ].join('\n');
  const ghz = dispatch({ kind: 'quantumQasm', qasm: ghzQasm, seed: 13, readoutFidelity: 1.0 }, 'qasm-ghz');
  assert.equal(ghz.admitted, true);
  assert.equal(ghz.data.nQubits, 3);
  assert.equal(ghz.data.bits[0], ghz.data.bits[1]);
  assert.equal(ghz.data.bits[1], ghz.data.bits[2]);

  const dragQasm = [
    'OPENQASM 3.0;',
    'qubit[1] q;',
    'bit[1] c;',
    'pulse { drag q[0], 20.0, 5.0, 0.25, 25.0; }',
    'c[0] = measure q[0];',
  ].join('\n');
  const drag = dispatch({ kind: 'quantumQasm', qasm: dragQasm, seed: 11, readoutFidelity: 0.99 }, 'qasm-drag');
  assert.equal(drag.admitted, true);
  assert.ok(Array.isArray(drag.data.pulseFidelities) && drag.data.pulseFidelities.length === 1);
  const fid = drag.data.pulseFidelities[0].average_fidelity_vs_x ?? drag.data.pulseFidelities[0].averageFidelityVsX;
  assert.ok(Number.isFinite(fid) && fid > 0.5 && fid <= 1.0);

  const refused7q = dispatch(
    { kind: 'quantumQasm', qasm: 'OPENQASM 2.0;\nqreg q[7];\ncreg c[7];\nh q[0];', seed: 7, readoutFidelity: 0.99 },
    'qasm-7q',
  );
  assert.equal(refused7q.admitted, false);
  assert.match(refused7q.reason, /7|6|interactive|qubit/i);

  const malformed = dispatch(
    { kind: 'quantumQasm', qasm: 'OPENQASM 2.0;\nqreg q[2];\nbogus_gate q[0];', seed: 7, readoutFidelity: 0.99 },
    'qasm-bad',
  );
  assert.equal(malformed.admitted, false);
  assert.match(malformed.reason, /parse|bogus_gate|unsupported/i);
});

test('WP-8.4: Hybrid RV32IM feedback hits both conditional outcomes with timing, T1/T2 idle & cryo heat', (t) => {
  const dispatch = loadWasmKernel();
  if (!dispatch) return t.skip('WASM kernel not built');

  let seed0 = null;
  let seed1 = null;
  for (let seed = 0; seed < 32; seed++) {
    const r = dispatch(
      {
        kind: 'quantumHybrid',
        program: 'feedback',
        nQubits: 2,
        clockMhz: 500,
        drivePowerW: 1e-6,
        seed,
        readoutFidelity: 1.0,
      },
      `hybrid-${seed}`,
    );
    assert.equal(r.admitted, true);
    assert.equal(r.provenance.badge, 'SIMULATED_NOISY_QUANTUM');
    assert.ok(r.data.controlLatencyCycles > 0);
    assert.ok(r.data.retiredInstructions > 0);
    assert.ok(r.data.controlLatencyS > 0);
    assert.ok(r.data.stageTempK > 0 && r.data.stageTempK < 1.2);
    assert.ok(r.data.heatBudgetW > 0);
    const bit = r.data.classicalBits[0];
    if (bit === 0 && seed0 === null) seed0 = seed;
    if (bit === 1 && seed1 === null) seed1 = seed;
    if (seed0 !== null && seed1 !== null) break;
  }
  assert.notEqual(seed0, null, 'Expected a seed producing branch 0');
  assert.notEqual(seed1, null, 'Expected a seed producing branch 1');

  const quench = dispatch(
    {
      kind: 'quantumHybrid',
      program: 'feedback',
      nQubits: 2,
      clockMhz: 500,
      drivePowerW: 0.5,
      seed: seed0,
      readoutFidelity: 1.0,
    },
    'hybrid-quench',
  );
  assert.equal(quench.admitted, false);
  assert.match(quench.reason, /Quench|heat|budget/i);
});

test('WP-8.4: 500-qubit QEC runs without dense allocation and returns rotated surface syndromes & decoder output', (t) => {
  const dispatch = loadWasmKernel();
  if (!dispatch) return t.skip('WASM kernel not built');

  const r = dispatch(
    {
      kind: 'quantumQec',
      code: 'rotated_surface',
      distance: 5,
      nQubits: 500,
      decoder: 'mwpm',
      p: 0.02,
      trials: 64,
      seed: 7,
    },
    'qec-500',
  );
  assert.equal(r.admitted, true);
  assert.equal(r.provenance.badge, 'SIMULATED_NOISY_QUANTUM');
  assert.equal(r.data.frameQubits, 500);
  assert.equal(r.data.denseAllocated, false);
  assert.equal(r.data.distance, 5);
  assert.ok(r.data.workingSetBytes > 0 && r.data.workingSetBytes < 1024 * 1024);
  assert.ok(Array.isArray(r.data.zSyndrome) && r.data.zSyndrome.length === 12);
  assert.ok(Array.isArray(r.data.xSyndrome) && r.data.xSyndrome.length === 12);

  const badP = dispatch(
    { kind: 'quantumQec', code: 'rotated_surface', distance: 5, nQubits: 500, decoder: 'mwpm', p: 0.9, trials: 10, seed: 7 },
    'qec-bad-p',
  );
  assert.equal(badP.admitted, false);
});

test('WP-8.4: Offline MPS reports exact vs truncated provenance and refuses over-budget requests fail-closed', (t) => {
  const dispatch = loadWasmKernel();
  if (!dispatch) return t.skip('WASM kernel not built');

  const ghz = dispatch(
    { kind: 'quantumMps', nQubits: 20, chiMax: 4, circuit: 'ghz', layers: 1, seed: 7 },
    'mps-ghz',
  );
  assert.equal(ghz.admitted, true);
  assert.equal(ghz.data.nQubits, 20);
  assert.equal(ghz.data.truncations, 0);
  assert.equal(ghz.data.mpsProvenance, 'SIMULATED_PHYSICS_MODEL');
  assert.equal(ghz.provenance.badge, 'SIMULATED_PHYSICS_MODEL');

  const trunc = dispatch(
    { kind: 'quantumMps', nQubits: 10, chiMax: 2, circuit: 'random', layers: 4, seed: 19 },
    'mps-trunc',
  );
  assert.equal(trunc.admitted, true);
  assert.ok(trunc.data.truncations > 0);
  assert.ok(trunc.data.truncationErrorNorm > 0);
  assert.equal(trunc.data.mpsProvenance, 'SIMULATED_NOISY_QUANTUM');
  assert.equal(trunc.provenance.badge, 'SIMULATED_NOISY_QUANTUM');

  const over = dispatch(
    { kind: 'quantumMps', nQubits: 600, chiMax: 64, circuit: 'ghz', layers: 1, seed: 7 },
    'mps-over',
  );
  assert.equal(over.admitted, false);
  assert.match(over.reason, /500|600|MPS|budget|exceed/i);
});
