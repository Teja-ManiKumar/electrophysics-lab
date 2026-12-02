import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, existsSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import * as chipEngine from '../packages/chip-engine/src/index.mjs';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const liveExecSrc = readFileSync(path.join(repoRoot, 'apps/electrophysics-3d/src/bays/soc/liveExec.ts'), 'utf8');
const liveExec = await import('data:text/javascript;base64,' + Buffer.from(liveExecSrc).toString('base64'));

function loadWasmKernel() {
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
        ? (p, l) => { throw new Error(mem ? dec.decode(new Uint8Array(mem.buffer, p, l)) : 'wasm panic'); }
        : () => 0;
    }
  }
  const inst = new WebAssembly.Instance(mod, imports);
  const exp = inst.exports;
  mem = exp.memory;
  return function dispatch(payload) {
    const req = enc.encode(JSON.stringify({
      version: 'ep-kernel/live/1',
      requestId: 'wp83-test',
      workspaceId: 'soc',
      payload,
    }));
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
}

test('WP-8.3: liveExec isolates runIds, exposes full regs, emits GPU packets, and refuses unknown programs', () => {
  const runner = liveExec.createLiveRunner(chipEngine);
  const s1 = runner.loadProgram('asm');
  assert.equal(s1.runId, 1);
  assert.equal(Array.isArray(s1.regs), true);
  assert.equal(s1.regs.length, 32);

  while (!runner.state().halted) runner.step();
  const doneAsm = runner.state();
  assert.equal(doneAsm.x5, 55);
  assert.equal(doneAsm.regs[5], 55);

  const s2 = runner.loadProgram('cbinary');
  assert.equal(s2.runId, 2);
  assert.equal(s2.packetsEmitted, 0);

  const gpuEvs = runner.gpuDispatch(3);
  assert.equal(gpuEvs.length, 3);
  assert.deepEqual(liveExec.packetRouteFor(gpuEvs[0]), { route: 2, dir: 1 });
  assert.equal(runner.state().packetsEmitted, 3);

  assert.throws(() => runner.loadProgram('unsupported-isa'), /unknown program kind/);
  // Previous runner state remains intact after refused load
  assert.equal(runner.state().kind, 'cbinary');
});

test('WP-8.3: ep-kernel chipStep verifies RV32IM registers, NoC delta parity, and DVFS thresholds', () => {
  const dispatch = loadWasmKernel();
  if (!dispatch) return;

  const { asm } = chipEngine;
  const sumWords = [
    asm.opImm(0, 5, 0, 0),
    asm.opImm(0, 6, 0, 10),
    asm.S(256, 5, 0, 2, 0x23),
    asm.I(256, 0, 2, 7, 0x03),
    asm.R(0, 6, 5, 0, 5, 0x33),
    asm.opImm(0, 6, 6, -1),
    asm.B(-16, 0, 6, 1, 0x63),
    asm.halt(),
  ];
  const nominal = dispatch({ kind: 'chipStep', programWords: sumWords, maxCycles: 256, m: 32, n: 32, k: 32, tileTempsC: [65] });
  assert.equal(nominal.admitted, true);
  assert.equal(nominal.data.regs[5], 55);
  assert.equal(nominal.data.regs[7], 54);
  assert.equal(nominal.data.dvfs.action, 'Hold');
  assert.equal(nominal.data.dvfs.freqAfterMhz, 1800);

  const refCmp = chipEngine.compareArchitectures({ M: 32, N: 32, K: 32 });
  assert.equal(nominal.data.soc.unifiedInt8Cycles, refCmp.unifiedInt8.totalCycles);
  assert.equal(nominal.data.soc.discreteInt8Cycles, refCmp.discreteInt8.totalCycles);

  const hot = dispatch({ kind: 'chipStep', programWords: [], maxCycles: 4, m: 32, n: 32, k: 32, tileTempsC: [140] });
  assert.equal(hot.admitted, true);
  assert.match(hot.data.dvfs.action, /Throttle/i);
  assert.ok(hot.data.dvfs.freqAfterMhz < hot.data.dvfs.freqBeforeMhz);

  const runaway = dispatch({ kind: 'chipStep', programWords: [], maxCycles: 4, m: 32, n: 32, k: 32, tileTempsC: [210] });
  assert.equal(runaway.admitted, true);
  assert.equal(runaway.data.dvfs.action, 'Runaway');
});

test('WP-8.3: ep-kernel chipGpu matches SIMT divergence model and refuses invalid launches fail-closed', () => {
  const dispatch = loadWasmKernel();
  if (!dispatch) return;

  const uniform = dispatch({ kind: 'chipGpu', lanes: 64, warpWidth: 32, seed: 42, divergentMod: 0 });
  assert.equal(uniform.admitted, true);
  assert.equal(uniform.data.cycles, 2);
  assert.equal(uniform.data.divergenceEvents, 0);
  assert.equal(uniform.data.occupancy, 1);

  const divergent = dispatch({ kind: 'chipGpu', lanes: 64, warpWidth: 32, seed: 42, divergentMod: 2 });
  assert.equal(divergent.admitted, true);
  assert.equal(divergent.data.cycles, 4); // 2x cycle cost for divergent warps
  assert.equal(divergent.data.divergenceEvents, 2);
  assert.equal(divergent.data.occupancy, 1);

  const partial = dispatch({ kind: 'chipGpu', lanes: 48, warpWidth: 32, seed: 7, divergentMod: 0 });
  assert.equal(partial.admitted, true);
  assert.equal(partial.data.occupancy, 0.75);

  const badZero = dispatch({ kind: 'chipGpu', lanes: 0, warpWidth: 32, seed: 1, divergentMod: 0 });
  assert.equal(badZero.admitted, false);
  assert.match(badZero.reason, /lanes=0/);

  const badHuge = dispatch({ kind: 'chipGpu', lanes: 4096, warpWidth: 32, seed: 1, divergentMod: 0 });
  assert.equal(badHuge.admitted, false);
});

test('WP-8.3: ep-kernel chipTpu verifies exact INT8 and Q4 outputs and refuses invalid extents', () => {
  const dispatch = loadWasmKernel();
  if (!dispatch) return;

  const int8 = dispatch({ kind: 'chipTpu', mode: 'int8', m: 16, n: 16, k: 16, gridP: 8 });
  assert.equal(int8.admitted, true);
  // Parity with chip-engine systolicMatmul
  const A = Array.from({ length: 16 }, (_, r) => Array.from({ length: 16 }, (_, c) => (((r * 16 + c) * 7 + 3) % 15) - 7));
  const B = Array.from({ length: 16 }, (_, r) => Array.from({ length: 16 }, (_, c) => (((r * 16 + c) * 5 + 1) % 11) - 5));
  const ref = chipEngine.systolicMatmul(A, B, { gridSize: 8 });
  const refChecksum = ref.C.flat().reduce((a, b) => a + b, 0);
  assert.equal(int8.data.cycles, ref.cycles);
  assert.equal(int8.data.macOps, ref.macOps);
  assert.equal(int8.data.checksum, refChecksum);

  const q4 = dispatch({ kind: 'chipTpu', mode: 'q4', m: 16, n: 16, k: 16, gridP: 8 });
  assert.equal(q4.admitted, true);
  assert.equal(q4.data.mode, 'q4');
  assert.equal(q4.data.dequantCycles, 4 * 8);
  assert.equal(q4.data.cycles, q4.data.computeCycles + q4.data.dequantCycles);
  assert.equal(q4.data.sampleDigits.length, 8);
  assert.equal(q4.data.sampleVoltagesV.length, 8);

  const badDim = dispatch({ kind: 'chipTpu', mode: 'int8', m: 0, n: 8, k: 8, gridP: 8 });
  assert.equal(badDim.admitted, false);

  const badMode = dispatch({ kind: 'chipTpu', mode: 'fp16', m: 8, n: 8, k: 8, gridP: 8 });
  assert.equal(badMode.admitted, false);
});
