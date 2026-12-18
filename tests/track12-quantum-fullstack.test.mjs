import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { existsSync as __track12ExistsSync } from 'node:fs';
const hasTrack12Wasm = __track12ExistsSync(new URL('../apps/electrophysics-3d/public/wasm/ep_kernel_wasm.wasm', import.meta.url));

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, '..');
const wasmPath = path.join(repoRoot, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');

let cachedWasm = null;
async function loadWasmDispatcher() {
  if (cachedWasm) return cachedWasm;
  const enc = new TextEncoder();
  const dec = new TextDecoder();
  const mod = await WebAssembly.compile(readFileSync(wasmPath));
  let mem = null;
  const imports = {};
  for (const imp of WebAssembly.Module.imports(mod)) {
    if (!imports[imp.module]) imports[imp.module] = {};
    if (imp.kind !== 'function') continue;
    imports[imp.module][imp.name] = imp.name.includes('wbindgen_throw')
      ? (ptr, len) => { throw new Error(dec.decode(new Uint8Array(mem.buffer, ptr, len))); }
      : () => 0;
  }
  const inst = await WebAssembly.instantiate(mod, imports);
  mem = inst.exports.memory;
  const exp = inst.exports;
  cachedWasm = (payload, workspaceId = 'quantum') => {
    const reqBytes = enc.encode(JSON.stringify({
      version: 'ep-kernel/live/1',
      requestId: 'track12-' + payload.kind + '-' + (payload.mode ?? payload.modality ?? 'run'),
      workspaceId,
      payload,
    }));
    const ptr = exp.ep_wasm_alloc(reqBytes.length);
    try {
      new Uint8Array(exp.memory.buffer, ptr, reqBytes.length).set(reqBytes);
      const outLen = exp.ep_wasm_dispatch(ptr, reqBytes.length);
      const outPtr = exp.ep_wasm_out_ptr();
      const len = Math.min(outLen, exp.ep_wasm_out_len());
      return JSON.parse(dec.decode(new Uint8Array(exp.memory.buffer, outPtr, len)));
    } finally {
      exp.ep_wasm_free(ptr, reqBytes.length);
    }
  };
  return cachedWasm;
}

test('Track 12 WASM: kickmixCompile covers compact Pareto invsqrt, t=2 RS DQI, dfthcsos, submission ZIP & fail-closed refusals', { skip: !hasTrack12Wasm && 'ep_kernel_wasm.wasm not built in this Node-only environment' }, async () => {
  const dispatch = await loadWasmDispatcher();

  const inv = dispatch({ kind: 'kickmixCompile', mode: 'invsqrt', inputBits: 10, compactPareto: true });
  assert.equal(inv.admitted, true);
  assert.equal(inv.data.verification.passed, true);
  assert.equal(inv.data.verification.ancilla_failures, 0);
  assert.ok(Array.isArray(inv.data.paretoFrontier) && inv.data.paretoFrontier.length >= 2);

  // DQI t=2 below 1375 shot floor MUST fail closed
  const dqiLow = dispatch({ kind: 'kickmixCompile', mode: 'dqi', dqiErrorWeight: 2, dqiShots: 512 });
  assert.equal(dqiLow.admitted, true);
  assert.equal(dqiLow.data.verification.passed, false);
  assert.ok(dqiLow.data.verification.refusal_reason);

  // DQI t=2 above shot floor passes with 0 errors
  const dqiOk = dispatch({ kind: 'kickmixCompile', mode: 'dqi', dqiErrorWeight: 2, dqiShots: 2048 });
  assert.equal(dqiOk.admitted, true);
  assert.equal(dqiOk.data.dqiErrorWeight, 2);
  assert.equal(dqiOk.data.verification.passed, true);
  assert.equal(dqiOk.data.verification.total_failures, 0);

  // DF-THC bundle strictly obeys <=128 qubit cap
  const chem = dispatch({ kind: 'kickmixCompile', mode: 'dfthcsos', numOrbitals: 8, thcRank: 16, numAngleLoaders: 4, angleBits: 10 });
  assert.equal(chem.admitted, true);
  assert.ok(chem.data.maxAngleQubits <= 128);
  assert.equal(chem.data.numAngleLoaders, 4);

  // Submission ZIP preflight
  const sub = dispatch({ kind: 'kickmixCompile', mode: 'submission_bundle' });
  assert.equal(sub.admitted, true);
  assert.equal(sub.data.preflight.valid, true);
  assert.equal(sub.data.preflight.wire_format_provenance, 'INTERNAL_EP_KICKMIX_V1');

  // Malformed custom KMX must refuse fail-closed
  const badKmx = dispatch({ kind: 'kickmixCompile', mode: 'verify_kmx', kmxSource: 'QUBITS 2\nBOGUS_OP q0 q1\n' });
  assert.equal(badKmx.admitted, false);
});

test('Track 12 WASM: quantumFullStack runs bottom-up 6-level CZ, I/Q readout, multi-round DEM & fail-closed cryostat bridge', { skip: !hasTrack12Wasm && 'ep_kernel_wasm.wasm not built in this Node-only environment' }, async () => {
  const dispatch = await loadWasmDispatcher();

  const sc = dispatch({
    kind: 'quantumFullStack',
    modality: 'superconducting_transmon',
    codeFamily: 'rotated_surface',
    decoder: 'erasure_aware_matching',
    distance: 5,
    rounds: 3,
    shots: 500,
    logicalQubits: 36,
    toffoliEquivalent: 1700,
    reactionDepth: 120,
    numMagicFactories: 2,
  });
  assert.equal(sc.admitted, true);
  assert.equal(sc.data.footprint.feasible, true);
  assert.ok(sc.data.calibration.extracted_noise.cz_2q_report.cz_gate_fidelity > 0.99);
  assert.ok(sc.data.calibration.extracted_noise.readout_iq_report.snr > 3.0);
  assert.ok(sc.data.footprint.cryostats_required >= 1);

  // Neutral atom modality uses heralded erasure threshold boost
  const atom = dispatch({
    kind: 'quantumFullStack',
    modality: 'neutral_atom_rb87',
    distance: 5,
    rounds: 3,
    shots: 500,
    logicalQubits: 36,
    toffoliEquivalent: 1700,
  });
  assert.equal(atom.admitted, true);
  assert.ok(atom.data.calibration.extracted_noise.p_erasure > 0);

  // Above-threshold noise must fail closed honestly
  const broken = dispatch({
    kind: 'quantumFullStack',
    modality: 'superconducting_transmon',
    overrideP2q: 0.05,
    shots: 200,
  });
  assert.equal(broken.admitted, true);
  assert.equal(broken.data.footprint.feasible, false);
  assert.ok(broken.data.footprint.refusal_reason);
});