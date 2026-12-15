import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  TRACK10B_DUMP_SCHEMA,
  buildAdaptiveRefTranDeck,
  verifyWave10bDumpSeal,
} from '../scripts/v4-oracles/track10b-spice-ngspice-oracle.mjs';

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
  assert.ok(
    exp.ep_wasm_alloc && exp.ep_wasm_dispatch && exp.ep_wasm_out_ptr && exp.ep_wasm_out_len && exp.ep_wasm_free && exp.memory,
    'ep_kernel_wasm.wasm must export alloc, dispatch, out_ptr, out_len, free, and memory',
  );

  cachedWasm = (payload, workspaceId = 'silicon') => {
    const reqBytes = enc.encode(JSON.stringify({
      version: 'ep-kernel/live/1',
      requestId: 'wave10b-' + payload.kind,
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

test('Wave 10B: verifyWave10bDumpSeal accepts valid SHA-256 seal and rejects 1-byte tamper fail-closed', () => {
  const payloadObj = {
    cases: Array.from({ length: 6 }, (_, i) => ({ id: `case-${i}`, kind: 'dc_batch' })),
  };
  const payloadJson = JSON.stringify(payloadObj);
  const sha = createHash('sha256').update(Buffer.from(payloadJson, 'utf8')).digest('hex');

  const valid = JSON.stringify({
    schema: TRACK10B_DUMP_SCHEMA,
    crateName: 'ep-circuit',
    payloadJson,
    payloadSha256: sha,
  });
  assert.equal(verifyWave10bDumpSeal(valid).ok, true);

  const tampered = JSON.stringify({
    schema: TRACK10B_DUMP_SCHEMA,
    crateName: 'ep-circuit',
    payloadJson: payloadJson.replace('case-0', 'case-X'),
    payloadSha256: sha,
  });
  const res = verifyWave10bDumpSeal(tampered);
  assert.equal(res.ok, false);
  assert.match(res.reason, /SHA-256 tamper/i);

  const badSchema = JSON.stringify({
    schema: 'wrong/0',
    crateName: 'ep-circuit',
    payloadJson,
    payloadSha256: sha,
  });
  assert.equal(verifyWave10bDumpSeal(badSchema).ok, false);

  const deck = buildAdaptiveRefTranDeck(
    {
      spiceDeck: '* RC\nVin in 0 PULSE(0 5 100u 1u 1u 2m 5m)\nR1 in out 1k\nC1 out 0 1u\n.end\n',
      probeNodes: ['out'],
      tStopS: 1.5e-3,
      hMaxS: 5e-5,
    },
    'C:\\tmp\\out.dat',
  );
  assert.equal((deck.match(/^\.end$/gm) ?? []).length, 1);
  assert.match(deck, /wrdata C:\/tmp\/out\.dat v\(out\)/);
});

test('Wave 10B WASM: spiceBatchSolve solves 1,050-node diode ladder, .SUBCKT PARAMS:+BSIM4 & refuses bad topologies/ASAP7', async (t) => {
  if (!existsSync(wasmPath)) {
    t.skip('ep_kernel_wasm.wasm not present');
    return;
  }
  const call = await loadWasmDispatcher();

  // 1. 1,050-node nonlinear 1N4148 diode-clamped ladder via sparse LU + voltage-limited Newton.
  const lines = ['* 1,050-node diode ladder', 'Vin n0 0 DC 5'];
  for (let k = 0; k < 1050; k += 1) {
    lines.push(`Rs${k} n${k} n${k + 1} 10`);
    if (k % 5 === 0) lines.push(`D${k} n${k + 1} 0 D1N4148`);
    lines.push(`Rg${k} n${k + 1} 0 2k`);
  }
  lines.push('.model D1N4148 D(IS=2.52e-9 N=1.752 RS=0.568)', '.end');

  const ladderResp = call({
    kind: 'spiceBatchSolve',
    mode: 'dc_homotopy',
    spiceSource: lines.join('\n'),
    probeNodes: ['n1', 'n100', 'n1050'],
  });
  assert.equal(ladderResp.admitted, true, `1,050-node ladder failed: ${ladderResp.reason}`);
  assert.equal(ladderResp.data.converged, true);
  assert.ok(ladderResp.data.nodeCount >= 1050);
  assert.ok(ladderResp.data.kclMaxResidualA < 1e-8);
  assert.ok(ladderResp.data.nodeVoltages.n1 > ladderResp.data.nodeVoltages.n100);
  assert.ok(ladderResp.data.homotopy.sparseNnzL + ladderResp.data.homotopy.sparseNnzU < 25000);

  // 2. .SUBCKT PARAMS: + '+' continuations + SKY130A BSIM4 binding.
  const bsimDeck = [
    '* SKY130A BSIM4 + .SUBCKT PARAMS:',
    '.subckt div2 in out gnd PARAMS:',
    '+ rtop=1k rbot=1k',
    'R1 in out {rtop}',
    'R2 out gnd {rbot}',
    '.ends',
    'Vdd vdd 0 DC 1.8',
    'X1 vdd mid 0 div2 PARAMS: rtop=1k rbot=2k',
    '.model sky130_fd_pr__nfet_01v8 NMOS (LEVEL=54 VTO=0.45)',
    'M1 drain mid 0 0 sky130_fd_pr__nfet_01v8 W=1u L=0.15u',
    'Rload vdd drain 2k',
    '.end',
  ].join('\n');
  const bsimResp = call({
    kind: 'spiceBatchSolve',
    mode: 'dc_homotopy',
    spiceSource: bsimDeck,
    probeNodes: ['mid', 'drain'],
  });
  assert.equal(bsimResp.admitted, true, `BSIM4 deck failed: ${bsimResp.reason}`);
  assert.ok(Math.abs(bsimResp.data.nodeVoltages.mid - 1.2) < 1e-6);
  assert.ok(bsimResp.data.nodeVoltages.drain > 0.05 && bsimResp.data.nodeVoltages.drain < 1.75);

  // 3. Fail-closed refusal on uncharacterized ASAP7 BSIM-CMG & floating DC island.
  const asapResp = call({
    kind: 'spiceBatchSolve',
    mode: 'dc_homotopy',
    spiceSource: 'Vdd vdd 0 DC 0.7\nM1 vdd vdd 0 0 asap7_nfet_rvt W=0.2u L=0.02u\n.end\n',
  });
  assert.equal(asapResp.admitted, false);

  const floatResp = call({
    kind: 'spiceBatchSolve',
    mode: 'dc_homotopy',
    spiceSource: 'V1 a 0 DC 5\nR1 a 0 1k\nRfloat x y 1k\n.end\n',
  });
  assert.equal(floatResp.admitted, false);
});

test('Wave 10B WASM: spiceBatchSolve tran_adaptive runs Bank-Coughran LTE TR-BDF2 with breakpoints', async (t) => {
  if (!existsSync(wasmPath)) {
    t.skip('ep_kernel_wasm.wasm not present');
    return;
  }
  const call = await loadWasmDispatcher();

  const rcResp = call({
    kind: 'spiceBatchSolve',
    mode: 'tran_adaptive',
    spiceSource: 'Vin in 0 PULSE(0 5 100u 1u 1u 2m 5m)\nR1 in out 1k\nC1 out 0 1u\n.end\n',
    probeNodes: ['out'],
    tStopS: 1.5e-3,
    hMaxS: 1e-4,
  });
  assert.equal(rcResp.admitted, true, `adaptive RC failed: ${rcResp.reason}`);
  assert.ok(rcResp.data.breakpointsHit >= 2);
  assert.ok(rcResp.data.acceptedSteps >= 15);
  assert.ok(rcResp.data.maxResidualNorm < 1e-8);

  const rectResp = call({
    kind: 'spiceBatchSolve',
    mode: 'tran_adaptive',
    spiceSource: [
      'Vin in 0 SIN(0 5 1000)',
      'D1 in out D1N4148',
      'Rload out 0 1k',
      'Cfilt out 0 4.7u',
      '.model D1N4148 D(IS=2.52e-9 N=1.752 RS=0.568)',
      '.end',
    ].join('\n'),
    probeNodes: ['out'],
    tStopS: 3.0e-3,
    hMaxS: 2e-5,
  });
  assert.equal(rectResp.admitted, true, `adaptive rectifier failed: ${rectResp.reason}`);
  const vPeak = Math.max(...rectResp.data.nodeWaveforms.out);
  assert.ok(vPeak > 4.0 && vPeak < 4.5, `unexpected rectifier peak=${vPeak}`);
});