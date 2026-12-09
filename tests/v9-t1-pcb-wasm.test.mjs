import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const wasmPath = path.join(repoRoot, 'apps', 'electrophysics-3d', 'public', 'wasm', 'ep_kernel_wasm.wasm');

const encoder = new TextEncoder();
const decoder = new TextDecoder();
let cached = null;

async function getWasm() {
  if (cached) return cached;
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
  cached = inst.exports;
  return cached;
}

async function dispatchWasm(payload) {
  const exp = await getWasm();
  const reqBytes = encoder.encode(JSON.stringify({
    version: 'ep-kernel/live/1',
    requestId: `v9-t1-${payload.kind}`,
    workspaceId: 'board',
    payload,
  }));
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
}

test('v9.0 Track 1: recompiled WASM kernel executes pcbRoute45 & pcbManufacture with JLCPCB .zip archive', async (t) => {
  if (!existsSync(wasmPath)) { t.skip('ep_kernel_wasm.wasm not built in this Node-only environment'); return; }
  const routeResp = await dispatchWasm({
    kind: 'pcbRoute45',
    idPrefix: 'T_USB',
    net: 'USB_DP',
    layer: 'FCu',
    widthMm: 0.22,
    x1Mm: 10.0,
    y1Mm: 10.0,
    x2Mm: 24.0,
    y2Mm: 16.0,
    horizFirst: true,
  });
  assert.equal(routeResp.admitted, true, routeResp.reason ?? 'expected pcbRoute45 admitted');
  assert.equal(routeResp.data.segments.length, 2);
  assert.ok(routeResp.data.totalLengthMm > 16.0);

  const mfgResp = await dispatchWasm({
    kind: 'pcbManufacture',
    includeZipBase64: true,
    assembly: {
      board: {
        name: 'EP_WASM_4L',
        width_mm: 50.0,
        height_mm: 40.0,
        stackup: {
          name: 'FR4-4L-1oz-1.6mm',
          layer_count: 4,
          board_thickness_mm: 1.6,
          outer_dielectric_h_mm: 0.20,
          outer_copper_um: 35.0,
          inner_copper_um: 17.5,
          er: 4.4,
          tan_delta: 0.02,
          via_plating_um: 25.0,
          tg_c: 130.0,
        },
        segments: routeResp.data.segments,
        vias: [],
      },
      footprints: [],
      pours: [],
    },
  });

  assert.equal(mfgResp.admitted, true, mfgResp.reason ?? 'expected pcbManufacture admitted');
  assert.equal(mfgResp.data.bundle.signoffPass, true);
  assert.ok(mfgResp.data.bundle.gerberFPaste.includes('%TF.FileFunction,Paste,Top*%'));
  assert.ok(typeof mfgResp.data.zipBase64 === 'string' && mfgResp.data.zipBytes > 1000);
  const zipBytes = Buffer.from(mfgResp.data.zipBase64, 'base64');
  assert.equal(zipBytes[0], 0x50);
  assert.equal(zipBytes[1], 0x4b);
  assert.equal(zipBytes[2], 0x03);
  assert.equal(zipBytes[3], 0x04);
});