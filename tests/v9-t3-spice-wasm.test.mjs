import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const wasmPath = path.join(repoRoot, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');
const encoder = new TextEncoder();
const decoder = new TextDecoder();

let cachedExp = null;
async function dispatchWasm(payload) {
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
    requestId: `v9-t3-${payload.mode}`,
    workspaceId: 'board',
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

test('v9.0 Track 3 Phase 1: recompiled WASM kernel executes SPICE OP, DC Sweep & AC Bode + 3D active part meshes exist', async (t) => {
  if (!existsSync(wasmPath)) { t.skip('ep_kernel_wasm.wasm not built in this Node-only environment'); return; }
  const zenerCir = '* Zener\nV1 in 0 DC 10\nR1 in out 1k\nD1 0 out 1N4733A\n.model 1N4733A D(IS=1e-14 N=1.0 BV=5.1 IBV=5m)\n.end\n';
  const op = await dispatchWasm({ kind: 'spiceAnalyze', mode: 'op', spiceSource: zenerCir });
  assert.equal(op.admitted, true, op.reason ?? 'expected OP admitted');
  assert.ok(Math.abs(op.data.nodeVoltages.out - 5.1) < 0.35);

  const sweep = await dispatchWasm({
    kind: 'spiceAnalyze',
    mode: 'dcSweep',
    spiceSource: zenerCir,
    sweepSource: 'V1',
    probeNode: 'out',
    startV: 0,
    stopV: 12,
    points: 25,
  });
  assert.equal(sweep.admitted, true);
  assert.equal(sweep.data.sweep.points.length, 25);

  const rcCir = '* RC LPF\nV1 in 0 AC 1\nR1 in out 1k\nC1 out 0 159.155n\n.end\n';
  const bode = await dispatchWasm({
    kind: 'spiceAnalyze',
    mode: 'acBode',
    spiceSource: rcCir,
    sweepSource: 'V1',
    probeNode: 'out',
    fStartHz: 10,
    fStopHz: 100000,
    points: 51,
  });
  assert.equal(bode.admitted, true, bode.reason ?? 'expected AC Bode admitted');
  assert.ok(Math.abs(bode.data.bode.f3dbHz - 1000) < 40);

  const bg = readFileSync(path.join(repoRoot, 'apps', 'electrophysics-3d', 'src', 'bays', 'board', 'breadboardGeometry.ts'), 'utf8');
  for (const kind of ['bjt_npn', 'opamp', 'reg_7805', 'potentiometer', 'seven_seg', 'oled_i2c']) {
    assert.ok(bg.includes(`'${kind}'`), `breadboardGeometry.ts missing 3D mesh for ${kind}`);
  }
});