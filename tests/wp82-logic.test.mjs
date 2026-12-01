import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.join(here, '..');
const ENGINE_TS = path.join(root, 'apps', 'electrophysics-3d', 'src', 'ui', 'logic', 'logicEngine.ts');
const source = readFileSync(ENGINE_TS, 'utf8');

assert.ok(!/^\s*import\s/m.test(source), 'logicEngine.ts must remain import-free for Node CI');
const L = await import('data:text/javascript;base64,' + Buffer.from(source).toString('base64'));

function makeCircuit(family, kind, a, b, customRadix = 5) {
  const spec = L.getRadixSpec(family, customRadix);
  const r = spec.radix;
  return {
    family,
    customRadix,
    gates: [{ id: 'gate_0', kind, label: kind + '_0', radix: r, position: [0, 0] }],
    wires: [
      { from: 'IN_A', to: 'gate_0', port: 'a', fromRadix: r, toRadix: r },
      { from: 'IN_B', to: 'gate_0', port: 'b', fromRadix: r, toRadix: r },
      { from: 'gate_0', to: 'OUT_Y', port: 'y', fromRadix: r, toRadix: r },
    ],
    inputs: { a, b },
  };
}

test('WP-8.2: simulates Binary, Balanced/Unbalanced Ternary, Q4 and Custom-Radix circuits with exact truth tables & margins', () => {
  const bin = L.simulateLogicCircuit(makeCircuit('binary', 'AND', 1, 1));
  assert.equal(bin.ok, true);
  assert.equal(bin.outputDigit, 1);
  assert.equal(bin.outputV, 1.8);
  assert.equal(bin.truthTable.length, 4);
  assert.equal(bin.noiseMarginV, 0.6);

  const tern = L.simulateLogicCircuit(makeCircuit('ternary-balanced', 'XOR', 2, 2));
  assert.equal(tern.ok, true);
  assert.equal(tern.outputDigit, 1); // (2 + 2) % 3 = 1
  assert.equal(tern.outputV, 0.9);
  assert.equal(tern.truthTable.length, 9);
  assert.equal(tern.noiseMarginV, 0.45);

  const q4 = L.simulateLogicCircuit(makeCircuit('q4', 'AND', 2, 1));
  assert.equal(q4.ok, true);
  assert.equal(q4.outputDigit, 1);
  assert.equal(q4.outputV, 0.6);
  assert.equal(q4.truthTable.length, 16);
  assert.equal(q4.noiseMarginV, 0.3);

  const custom5 = L.simulateLogicCircuit(makeCircuit('custom', 'OR', 4, 2, 5));
  assert.equal(custom5.ok, true);
  assert.equal(custom5.outputDigit, 4);
  assert.equal(custom5.truthTable.length, 25);
});

test('WP-8.2: refuses mixed-radix wires, out-of-budget circuits, and out-of-range stimuli fail-closed', () => {
  const mixed = makeCircuit('q4', 'AND', 2, 1);
  mixed.wires.push({ from: 'IN_A', to: 'gate_0', port: 'bad', fromRadix: 2, toRadix: 4 });
  const r1 = L.validateLogicCircuit(mixed);
  assert.equal(r1.ok, false);
  assert.match(r1.reason, /Mixed-radix connection refused/);

  const overBudget = makeCircuit('binary', 'AND', 1, 0);
  overBudget.gates = Array.from({ length: 65 }, (_, i) => ({
    id: 'g_' + i, kind: 'BUF', label: 'B' + i, radix: 2, position: [i, 0],
  }));
  const r2 = L.validateLogicCircuit(overBudget);
  assert.equal(r2.ok, false);
  assert.match(r2.reason, /exceeds 64-gate/);

  const badStim = makeCircuit('binary', 'AND', 3, 0);
  const r3 = L.validateLogicCircuit(badStim);
  assert.equal(r3.ok, false);
  assert.match(r3.reason, /out of range/);
});

test('WP-8.2: packages Custom 3D IC with SHA-256 contentSeal and refuses tampered imports fail-closed', async () => {
  const pkg = await L.packageCustomIc(makeCircuit('q4', 'AND', 2, 1), {
    icId: 'q4_and_macro',
    label: 'Q4 AND Macro',
  });
  assert.equal(pkg.format, 'invention-lab/custom-ic/1');
  assert.equal(pkg.icId, 'q4_and_macro');
  assert.equal(pkg.radixDomain, 'quaternary');
  assert.equal(pkg.verification.status, 'VERIFIED_AGAINST_INTERNAL_SOLVE');
  assert.match(pkg.contentSeal, /^[a-f0-9]{64}$/);

  const verified = await L.validateCustomIcPackage(JSON.stringify(pkg));
  assert.equal(verified.icId, 'q4_and_macro');

  const tampered = JSON.parse(JSON.stringify(pkg));
  tampered.label = 'Tampered Macro';
  await assert.rejects(() => L.validateCustomIcPackage(tampered), /contentSeal mismatch/);
});

test('WP-8.2: ALU composer evaluates Binary, Ternary, and Q4 operands and matches WASM kernel when present', (t) => {
  const binAdd = L.evaluateAluModel('binary', 'ADD', 1, 1);
  assert.equal(binAdd.result, 0);
  assert.equal(binAdd.carry, 1);

  const ternAdd = L.evaluateAluModel('ternary-balanced', 'ADD', 2, 2);
  assert.equal(ternAdd.result, 1);
  assert.equal(ternAdd.carry, 1);

  const q4Add = L.evaluateAluModel('q4', 'ADD', 2, 3);
  assert.equal(q4Add.result, 1);
  assert.equal(q4Add.carry, 1);

  const wasmPath = path.join(root, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');
  if (!existsSync(wasmPath)) {
    if (process.env.EP_REQUIRE_WASM === '1') {
      assert.fail('EP_REQUIRE_WASM=1 set but ep_kernel_wasm.wasm is missing');
    }
    t.skip('ep_kernel_wasm.wasm not present in this Node-only environment');
    return;
  }

  const bytes = readFileSync(wasmPath);
  const mod = new WebAssembly.Module(bytes);
  const decoder = new TextDecoder();
  const encoder = new TextEncoder();
  let mem = null;
  const imports = {};
  for (const imp of WebAssembly.Module.imports(mod)) {
    if (!imports[imp.module]) imports[imp.module] = {};
    if (imp.kind !== 'function') continue;
    imports[imp.module][imp.name] = imp.name.includes('wbindgen_throw')
      ? (ptr, len) => { throw new Error(mem ? decoder.decode(new Uint8Array(mem.buffer, ptr, len)) : 'wasm panic'); }
      : () => 0;
  }
  const inst = new WebAssembly.Instance(mod, imports);
  const exp = inst.exports;
  mem = exp.memory;
  const dispatch = (reqObj) => {
    const reqBytes = encoder.encode(JSON.stringify(reqObj));
    const ptr = exp.ep_wasm_alloc(reqBytes.length);
    try {
      new Uint8Array(exp.memory.buffer, ptr, reqBytes.length).set(reqBytes);
      const outLen = exp.ep_wasm_dispatch(ptr, reqBytes.length);
      const outPtr = exp.ep_wasm_out_ptr();
      const actualLen = exp.ep_wasm_out_len();
      return JSON.parse(decoder.decode(new Uint8Array(exp.memory.buffer, outPtr, Math.min(outLen, actualLen))));
    } finally {
      exp.ep_wasm_free(ptr, reqBytes.length);
    }
  };

  for (const [family, expectedId, radix] of [
    ['binary', 'alu_binary', 2],
    ['balanced_ternary', 'alu_balanced_ternary', 3],
    ['q4', 'alu_q4', 4],
  ]) {
    const res = dispatch({
      version: 'ep-kernel/live/1',
      requestId: 'wp82-alu-' + family,
      workspaceId: 'logic',
      payload: { kind: 'logicAlu', family },
    });
    assert.equal(res.admitted, true);
    assert.equal(res.data.icId, expectedId);
    assert.equal(res.data.radix, radix);
  }
});
